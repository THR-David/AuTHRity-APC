#!/usr/bin/env bash
set -euo pipefail

# Bootstrap AuTHRity Runtime systemd services on Ubuntu 24.04+ (VM or Proxmox LXC)
# Usage:
#   ./install-linux.sh [--plain-http] [--tag v0.1.0] [--no-virtual-plant]

REPO="${AUTHRITY_REPO:-THR-David/AuTHRity-APC}"
BRANCH="${AUTHRITY_BRANCH:-main}"
RAW_BASE="https://raw.githubusercontent.com/${REPO}/${BRANCH}/deploy/systemd"
PLAIN_HTTP="false"
TARGET_TAG=""
ENABLE_VP="true"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --plain-http)
            PLAIN_HTTP="true"
            shift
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

echo "=== Installing AuTHRity Runtime (systemd) ==="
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

fetch_unit_or_script "authrity-opcua.service" "/etc/systemd/system/authrity-opcua.service" 0644
fetch_unit_or_script "authrity-controller-host.service" "/etc/systemd/system/authrity-controller-host.service" 0644
fetch_unit_or_script "authrity-hmi.service" "/etc/systemd/system/authrity-hmi.service" 0644
fetch_unit_or_script "authrity-virtual-plant.service" "/etc/systemd/system/authrity-virtual-plant.service" 0644
fetch_unit_or_script "authrity-update" "/usr/local/bin/authrity-update" 0755

systemctl daemon-reload
systemctl enable authrity-opcua.service authrity-controller-host.service authrity-hmi.service >/dev/null
if [[ "${ENABLE_VP}" == "true" ]]; then
    systemctl enable authrity-virtual-plant.service >/dev/null
fi

AUTHRITY_REPO="${REPO}" AUTHRITY_PLAIN_HTTP="${PLAIN_HTTP}" /usr/local/bin/authrity-update ${TARGET_TAG}

if [[ "${ENABLE_VP}" != "true" ]]; then
    systemctl stop authrity-virtual-plant.service || true
    systemctl disable authrity-virtual-plant.service || true
fi

IP_ADDR="$(hostname -I 2>/dev/null | awk '{print $1}')"
echo ""
echo "=== AuTHRity Installed & Running ==="
echo "  Web HMI:         http://${IP_ADDR:-localhost}:3000  (default login: admin / password)"
echo "  Controller Host: http://${IP_ADDR:-localhost}:8080"
echo "  Update anytime:  authrity-update"
echo "  View logs:       journalctl -u authrity-hmi -u authrity-controller-host -f"
