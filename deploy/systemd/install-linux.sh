#!/usr/bin/env bash
set -euo pipefail

# Bootstrap AuTHRity Runtime systemd services on Ubuntu 24.04+ (VM or Proxmox LXC)
#
# Usage:
#   Full Stack (default):
#     ./install-linux.sh [--plain-http] [--opc-bind-lan] [--tag v0.2.0] [--no-virtual-plant]
#
#   Controller Host Only (worker node connecting to an existing OPC UA Server):
#     ./install-linux.sh --controller-host-only --opc-host 192.168.50.219 \
#       [--opc-port 4855] [--opc-api-port 9090] [--api-key secret-deploy-key] [--tag v0.2.0]

REPO="${AUTHRITY_REPO:-THR-David/AuTHRity-APC}"
BRANCH="${AUTHRITY_BRANCH:-main}"
RAW_BASE="https://raw.githubusercontent.com/${REPO}/${BRANCH}/deploy/systemd"
INSTALL_DIR="${AUTHRITY_DIR:-/opt/authrity}"

ROLE="full"
PLAIN_HTTP="false"
OPC_BIND_LAN="false"
TARGET_TAG=""
ENABLE_VP="true"
OPC_HOST=""
OPC_PORT="4855"
OPC_API_PORT="9090"
API_KEY="secret-deploy-key"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --controller-host-only)
            ROLE="controller-host"
            shift
            ;;
        --plain-http)
            PLAIN_HTTP="true"
            shift
            ;;
        --opc-bind-lan)
            OPC_BIND_LAN="true"
            shift
            ;;
        --opc-host)
            OPC_HOST="${2:?Missing value for --opc-host}"
            shift 2
            ;;
        --opc-port)
            OPC_PORT="${2:?Missing value for --opc-port}"
            shift 2
            ;;
        --opc-api-port)
            OPC_API_PORT="${2:?Missing value for --opc-api-port}"
            shift 2
            ;;
        --api-key)
            API_KEY="${2:?Missing value for --api-key}"
            shift 2
            ;;
        --tag)
            TARGET_TAG="${2:?Missing tag value for --tag}"
            shift 2
            ;;
        --no-virtual-plant)
            ENABLE_VP="false"
            shift
            ;;
        *)
            echo "Unknown option: $1" >&2
            exit 1
            ;;
    esac
done

if [[ "$(id -u)" -ne 0 ]]; then
    echo "Please run as root (e.g. sudo $0)." >&2
    exit 1
fi

if [[ "${ROLE}" == "controller-host" && -z "${OPC_HOST}" ]]; then
    OPC_HOST="127.0.0.1"
fi

echo "=== Installing AuTHRity Runtime (systemd, profile=${ROLE}) ==="
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends curl ca-certificates tar python3 >/dev/null

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" 2>/dev/null && pwd || true)"

fetch_unit_or_script() {
    local name="$1"
    local dst="$2"
    local mode="$3"
    if [[ -n "${SCRIPT_DIR}" && -f "${SCRIPT_DIR}/${name}" ]]; then
        install -m "${mode}" "${SCRIPT_DIR}/${name}" "${dst}"
    else
        curl -fsSL "${RAW_BASE}/${name}" -o "${dst}"
        chmod "${mode}" "${dst}"
    fi
}

fetch_unit_or_script "authrity-controller-host.service" "/etc/systemd/system/authrity-controller-host.service" 0644
fetch_unit_or_script "authrity-update" "/usr/local/bin/authrity-update" 0755
ln -sf /usr/local/bin/authrity-update /usr/bin/authrity-update

IP_ADDR="$(hostname -I 2>/dev/null | awk '{print $1}')"

if [[ "${ROLE}" == "controller-host" ]]; then
    # Worker node: enable ONLY controller_host and wire remote OPC UA connection
    mkdir -p /etc/authrity "${INSTALL_DIR}/controller_host/config" "${INSTALL_DIR}/controller_host/models"

    cat <<EOF > /etc/authrity/controller-host.env
# AuTHRity Controller Host environment overrides (preserved across authrity-update)
OPC_API_URL=http://${OPC_HOST}:${OPC_API_PORT}
HOST_API_KEY=${API_KEY}
EOF
    chmod 0600 /etc/authrity/controller-host.env

    if [[ ! -e "${INSTALL_DIR}/controller_host/config/opc_client.env" ]]; then
        cat <<EOF > "${INSTALL_DIR}/controller_host/config/opc_client.env"
# Controller Host OPC client defaults (also editable live from Web HMI Settings)
OPC_URL=opc.tcp://${OPC_HOST}:${OPC_PORT}
AUTH_MODE=username
SECURITY_POLICY=Basic256Sha256
MESSAGE_MODE=SignAndEncrypt
USERNAME=apc_engine
PASSWORD=password
EOF
        echo "  Seeded ${INSTALL_DIR}/controller_host/config/opc_client.env -> opc.tcp://${OPC_HOST}:${OPC_PORT}"
    fi

    systemctl daemon-reload
    systemctl enable authrity-controller-host.service >/dev/null

    AUTHRITY_REPO="${REPO}" \
    AUTHRITY_ROLE="controller-host" \
        /usr/local/bin/authrity-update ${TARGET_TAG}

    echo ""
    echo "=== AuTHRity Controller Host Installed & Running ==="
    echo "  Controller Host:     http://${IP_ADDR:-localhost}:8080"
    echo "  Target OPC UA:       opc.tcp://${OPC_HOST}:${OPC_PORT}"
    echo "  Target OPC Sync API: http://${OPC_HOST}:${OPC_API_PORT}"
    echo "  Register in HMI:     Settings -> Infrastructure -> Controller Host Registry"
    echo "  Update anytime:      authrity-update"
    echo "  View logs:           journalctl -u authrity-controller-host -f"
else
    # Full Stack node
    fetch_unit_or_script "authrity-opcua.service" "/etc/systemd/system/authrity-opcua.service" 0644
    fetch_unit_or_script "authrity-hmi.service" "/etc/systemd/system/authrity-hmi.service" 0644
    fetch_unit_or_script "authrity-virtual-plant.service" "/etc/systemd/system/authrity-virtual-plant.service" 0644

    systemctl daemon-reload
    systemctl enable authrity-opcua.service authrity-controller-host.service authrity-hmi.service >/dev/null
    if [[ "${ENABLE_VP}" == "true" ]]; then
        systemctl enable authrity-virtual-plant.service >/dev/null
    else
        systemctl disable authrity-virtual-plant.service >/dev/null 2>&1 || true
    fi

    BIND_HOST=""
    if [[ "${OPC_BIND_LAN}" == "true" && -n "${IP_ADDR}" ]]; then
        BIND_HOST="${IP_ADDR}"
    fi

    AUTHRITY_REPO="${REPO}" \
    AUTHRITY_ROLE="full" \
    AUTHRITY_PLAIN_HTTP="${PLAIN_HTTP}" \
    AUTHRITY_OPC_BIND_HOST="${BIND_HOST}" \
        /usr/local/bin/authrity-update ${TARGET_TAG}

    OPC_DISPLAY_HOST="${BIND_HOST:-localhost}"
    echo ""
    echo "=== AuTHRity Full Stack Installed & Running ==="
    echo "  Web HMI:         http://${IP_ADDR:-localhost}:3000  (default login: admin / password)"
    echo "  Controller Host: http://${IP_ADDR:-localhost}:8080"
    echo "  OPC UA Server:   opc.tcp://${OPC_DISPLAY_HOST}:4855  (Hot-Reload API: http://${IP_ADDR:-localhost}:9090)"
    echo "  Update anytime:  authrity-update"
    echo "  View logs:       journalctl -u authrity-hmi -u authrity-controller-host -f"
fi
