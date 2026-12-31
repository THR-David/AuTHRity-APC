#!/usr/bin/env bash
set -euo pipefail

# Proxmox VE Helper Script — Create an Ubuntu 24.04 LXC running AuTHRity 2.0 Runtime
# Supports both Full Stack and Controller-Host-only worker nodes!
#
# Run directly on your Proxmox VE host shell:
#   bash -c "$(curl -fsSL https://raw.githubusercontent.com/THR-David/AuTHRity-APC/main/deploy/systemd/proxmox-create-lxc.sh)"
#
# Optional non-interactive environment overrides:
#   Full Stack:
#     ROLE=full CTID=220 HOSTNAME=authrity OPC_BIND_LAN=yes RAM=1024 CORES=2 DISK=8 bash -c "..."
#   Controller Host Only (connects to existing OPC UA Server):
#     ROLE=controller-host CTID=221 HOSTNAME=authrity-host OPC_HOST=192.168.50.219 RAM=512 DISK=4 bash -c "..."

REPO="${AUTHRITY_REPO:-THR-David/AuTHRity-APC}"
BRANCH="${AUTHRITY_BRANCH:-main}"
INSTALL_URL="https://raw.githubusercontent.com/${REPO}/${BRANCH}/deploy/systemd/install-linux.sh"

if ! command -v pct >/dev/null 2>&1 || ! command -v pveam >/dev/null 2>&1; then
    echo "This script must be run on a Proxmox VE host shell (pct/pveam not found)." >&2
    exit 1
fi

DEFAULT_CTID="${CTID:-$(pvesh get /cluster/nextid 2>/dev/null || echo 220)}"
ROLE="${ROLE:-}"
OPC_HOST="${OPC_HOST:-}"
OPC_PORT="${OPC_PORT:-4855}"
OPC_API_PORT="${OPC_API_PORT:-9090}"
API_KEY="${API_KEY:-secret-deploy-key}"
OPC_BIND_LAN="${OPC_BIND_LAN:-yes}"
STORAGE="${STORAGE:-local-lvm}"
TEMPLATE_STORAGE="${TEMPLATE_STORAGE:-local}"
BRIDGE="${BRIDGE:-vmbr0}"
IP_CFG="${IP_CFG:-dhcp}"
TAG_ARG="${AUTHRITY_TAG:-}"

if [[ -t 0 && -z "${CTID:-}" ]]; then
    echo "=== AuTHRity 2.0 Proxmox LXC Setup ==="
    if [[ -z "${ROLE}" ]]; then
        echo ""
        echo "Install Profile:"
        echo "  1) Full Stack            (OPC UA Server + Controller Host + Web HMI + Virtual Plant)"
        echo "  2) Controller Host Only  (Worker node connecting to an existing OPC UA Server)"
        read -rp "Choose profile [1]: " PROFILE_CHOICE
        case "${PROFILE_CHOICE:-1}" in
            2|controller-host|host)
                ROLE="controller-host"
                ;;
            *)
                ROLE="full"
                ;;
        esac
    fi

    if [[ "${ROLE}" == "controller-host" ]]; then
        DEFAULT_HOSTNAME="${HOSTNAME:-authrity-host}"
        DEFAULT_RAM="${RAM:-512}"
        DEFAULT_SWAP="${SWAP:-256}"
        DEFAULT_CORES="${CORES:-2}"
        DEFAULT_DISK="${DISK:-4}"
    else
        DEFAULT_HOSTNAME="${HOSTNAME:-authrity}"
        DEFAULT_RAM="${RAM:-1024}"
        DEFAULT_SWAP="${SWAP:-512}"
        DEFAULT_CORES="${CORES:-2}"
        DEFAULT_DISK="${DISK:-8}"
    fi

    echo ""
    read -rp "Container ID [${DEFAULT_CTID}]: " INPUT_CTID
    CTID="${INPUT_CTID:-${DEFAULT_CTID}}"
    read -rp "Hostname [${DEFAULT_HOSTNAME}]: " INPUT_HOST
    HOSTNAME="${INPUT_HOST:-${DEFAULT_HOSTNAME}}"
    read -rp "RAM in MB [${DEFAULT_RAM}]: " INPUT_RAM
    RAM="${INPUT_RAM:-${DEFAULT_RAM}}"
    SWAP="${DEFAULT_SWAP}"
    read -rp "CPU Cores [${DEFAULT_CORES}]: " INPUT_CORES
    CORES="${INPUT_CORES:-${DEFAULT_CORES}}"
    read -rp "Disk size in GB [${DEFAULT_DISK}]: " INPUT_DISK
    DISK="${INPUT_DISK:-${DEFAULT_DISK}}"
    read -rp "Rootfs Storage [${STORAGE}]: " INPUT_STORAGE
    STORAGE="${INPUT_STORAGE:-${STORAGE}}"
    read -rp "Template Storage [${TEMPLATE_STORAGE}]: " INPUT_TPL_ST
    TEMPLATE_STORAGE="${INPUT_TPL_ST:-${TEMPLATE_STORAGE}}"
    read -rp "Network Bridge [${BRIDGE}]: " INPUT_BRIDGE
    BRIDGE="${INPUT_BRIDGE:-${BRIDGE}}"

    if [[ "${ROLE}" == "controller-host" ]]; then
        echo ""
        echo "--- Remote OPC UA Server Connection ---"
        while [[ -z "${OPC_HOST}" ]]; do
            read -rp "Existing OPC UA Server IP/Host (e.g. 192.168.50.219): " OPC_HOST
            if [[ -z "${OPC_HOST}" ]]; then
                echo "Please enter the IP address or hostname of your existing OPC UA Server."
            fi
        done
        read -rp "OPC UA Port [${OPC_PORT}]: " INPUT_OPC_PORT
        OPC_PORT="${INPUT_OPC_PORT:-${OPC_PORT}}"
        read -rp "OPC UA Hot-Reload API Port [${OPC_API_PORT}]: " INPUT_API_PORT
        OPC_API_PORT="${INPUT_API_PORT:-${OPC_API_PORT}}"
        read -rp "Controller Host Deploy API Key [${API_KEY}]: " INPUT_API_KEY
        API_KEY="${INPUT_API_KEY:-${API_KEY}}"
    else
        echo ""
        read -rp "Expose OPC UA Server on LXC LAN IP for multi-host / remote clients? [Y/n]: " INPUT_LAN
        case "${INPUT_LAN:-Y}" in
            n|N|no|NO)
                OPC_BIND_LAN="no"
                ;;
            *)
                OPC_BIND_LAN="yes"
                ;;
        esac
    fi
else
    ROLE="${ROLE:-full}"
    CTID="${DEFAULT_CTID}"
    if [[ "${ROLE}" == "controller-host" ]]; then
        HOSTNAME="${HOSTNAME:-authrity-host}"
        RAM="${RAM:-512}"
        SWAP="${SWAP:-256}"
        CORES="${CORES:-2}"
        DISK="${DISK:-4}"
        if [[ -z "${OPC_HOST}" ]]; then
            echo "ROLE=controller-host requires OPC_HOST=<opcua-server-ip> in non-interactive mode." >&2
            exit 1
        fi
    else
        HOSTNAME="${HOSTNAME:-authrity}"
        RAM="${RAM:-1024}"
        SWAP="${SWAP:-512}"
        CORES="${CORES:-2}"
        DISK="${DISK:-8}"
    fi
fi

if pct status "${CTID}" >/dev/null 2>&1; then
    echo "Container ID ${CTID} already exists! Pick a different CTID." >&2
    exit 1
fi

echo ""
echo "Updating Proxmox appliance template list..."
pveam update >/dev/null

TEMPLATE_NAME="$(pveam available --section system | awk '/ubuntu-24\.04-standard/ {print $2}' | sort -V | tail -n 1)"
if [[ -z "${TEMPLATE_NAME}" ]]; then
    echo "Could not find an ubuntu-24.04-standard template via pveam." >&2
    exit 1
fi

if ! pveam list "${TEMPLATE_STORAGE}" | grep -q "${TEMPLATE_NAME}"; then
    echo "Downloading ${TEMPLATE_NAME} to ${TEMPLATE_STORAGE}..."
    pveam download "${TEMPLATE_STORAGE}" "${TEMPLATE_NAME}"
fi

echo "Creating unprivileged LXC ${CTID} (${HOSTNAME}, profile=${ROLE}, ${CORES} vCPU, ${RAM}MB RAM, ${DISK}GB on ${STORAGE})..."
pct create "${CTID}" "${TEMPLATE_STORAGE}:vztmpl/${TEMPLATE_NAME}" \
    --hostname "${HOSTNAME}" \
    --cores "${CORES}" \
    --memory "${RAM}" \
    --swap "${SWAP}" \
    --rootfs "${STORAGE}:${DISK}" \
    --net0 "name=eth0,bridge=${BRIDGE},ip=${IP_CFG}" \
    --unprivileged 1 \
    --features nesting=1 \
    --onboot 1 \
    --start 1

echo -n "Waiting for container ${CTID} network..."
CT_IP=""
for _ in $(seq 1 30); do
    CT_IP="$(pct exec "${CTID}" -- hostname -I 2>/dev/null | awk '{print $1}' || true)"
    if [[ -n "${CT_IP}" ]]; then
        echo " ${CT_IP}"
        break
    fi
    sleep 1
    echo -n "."
done

if [[ -z "${CT_IP}" ]]; then
    echo ""
    echo "Warning: Container did not acquire an IP within 30s; continuing anyway..."
fi

echo "Bootstrapping AuTHRity Runtime (${ROLE}) inside LXC ${CTID}..."
INSTALL_ARGS=()
if [[ "${ROLE}" == "controller-host" ]]; then
    INSTALL_ARGS+=(--controller-host-only --opc-host "${OPC_HOST}" --opc-port "${OPC_PORT}" --opc-api-port "${OPC_API_PORT}" --api-key "${API_KEY}")
else
    INSTALL_ARGS+=(--plain-http)
    if [[ "${OPC_BIND_LAN}" == "yes" ]]; then
        INSTALL_ARGS+=(--opc-bind-lan)
    fi
fi
if [[ -n "${TAG_ARG}" ]]; then
    INSTALL_ARGS+=(--tag "${TAG_ARG}")
fi

printf -v QUOTED_ARGS '%q ' "${INSTALL_ARGS[@]}"
pct exec "${CTID}" -- bash -c "apt-get update -qq && apt-get install -y -qq curl ca-certificates >/dev/null && curl -fsSL '${INSTALL_URL}' | bash -s -- ${QUOTED_ARGS}"

echo ""
echo "==================================================================="
if [[ "${ROLE}" == "controller-host" ]]; then
    echo "  AuTHRity 2.0 Controller Host LXC ${CTID} (${HOSTNAME}) is ready!"
    echo "  Controller Host:  http://${CT_IP:-<lxc-ip>}:8080"
    echo "  Target OPC UA:    opc.tcp://${OPC_HOST}:${OPC_PORT}"
    echo "  Target Sync API:  http://${OPC_HOST}:${OPC_API_PORT}"
    echo "  Next step in HMI: Settings -> Infrastructure -> Controller Host Registry"
    echo "                    -> + Add -> http://${CT_IP:-<lxc-ip>}:8080"
    echo "  Update anytime:   pct exec ${CTID} -- authrity-update"
    echo "  View logs:        pct exec ${CTID} -- journalctl -u authrity-controller-host -f"
else
    echo "  AuTHRity 2.0 Full Stack LXC ${CTID} (${HOSTNAME}) is ready!"
    echo "  Web HMI:          http://${CT_IP:-<lxc-ip>}:3000  (admin / password)"
    echo "  Controller Host:  http://${CT_IP:-<lxc-ip>}:8080"
    if [[ "${OPC_BIND_LAN}" == "yes" && -n "${CT_IP}" ]]; then
        echo "  OPC UA Server:    opc.tcp://${CT_IP}:4855  (LAN multi-host ready!)"
        echo "                    Tip: reserve ${CT_IP} in your DHCP server or set a static IP."
    else
        echo "  OPC UA Server:    opc.tcp://localhost:4855  (local only)"
    fi
    echo "  Update anytime:   pct exec ${CTID} -- authrity-update"
    echo "  View logs:        pct exec ${CTID} -- journalctl -u authrity-hmi -f"
fi
echo "==================================================================="
