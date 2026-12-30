#!/usr/bin/env bash
set -euo pipefail

# Proxmox VE Helper Script — Create an Ubuntu 24.04 LXC running AuTHRity 2.0 Runtime
# Run directly on your Proxmox VE host shell:
#   bash -c "$(curl -fsSL https://raw.githubusercontent.com/THR-David/AuTHRity-APC/main/deploy/systemd/proxmox-create-lxc.sh)"
#
# Optional environment overrides (non-interactive or custom):
#   CTID=220 HOSTNAME=authrity RAM=1024 CORES=2 DISK=8 STORAGE=local-lvm TEMPLATE_STORAGE=local BRIDGE=vmbr0 bash -c "..."

REPO="${AUTHRITY_REPO:-THR-David/AuTHRity-APC}"
BRANCH="${AUTHRITY_BRANCH:-main}"
INSTALL_URL="https://raw.githubusercontent.com/${REPO}/${BRANCH}/deploy/systemd/install-linux.sh"

if ! command -v pct >/dev/null 2>&1 || ! command -v pveam >/dev/null 2>&1; then
    echo "This script must be run on a Proxmox VE host shell (pct/pveam not found)." >&2
    exit 1
fi

DEFAULT_CTID="${CTID:-$(pvesh get /cluster/nextid 2>/dev/null || echo 220)}"
HOSTNAME="${HOSTNAME:-authrity}"
RAM="${RAM:-1024}"
SWAP="${SWAP:-512}"
CORES="${CORES:-2}"
DISK="${DISK:-8}"
STORAGE="${STORAGE:-local-lvm}"
TEMPLATE_STORAGE="${TEMPLATE_STORAGE:-local}"
BRIDGE="${BRIDGE:-vmbr0}"
IP_CFG="${IP_CFG:-dhcp}"
TAG_ARG="${AUTHRITY_TAG:-}"

if [[ -t 0 && -z "${CTID:-}" ]]; then
    echo "=== AuTHRity 2.0 Proxmox LXC Setup ==="
    read -rp "Container ID [${DEFAULT_CTID}]: " INPUT_CTID
    CTID="${INPUT_CTID:-${DEFAULT_CTID}}"
    read -rp "Hostname [${HOSTNAME}]: " INPUT_HOST
    HOSTNAME="${INPUT_HOST:-${HOSTNAME}}"
    read -rp "RAM in MB [${RAM}]: " INPUT_RAM
    RAM="${INPUT_RAM:-${RAM}}"
    read -rp "CPU Cores [${CORES}]: " INPUT_CORES
    CORES="${INPUT_CORES:-${CORES}}"
    read -rp "Disk size in GB [${DISK}]: " INPUT_DISK
    DISK="${INPUT_DISK:-${DISK}}"
    read -rp "Rootfs Storage [${STORAGE}]: " INPUT_STORAGE
    STORAGE="${INPUT_STORAGE:-${STORAGE}}"
    read -rp "Template Storage [${TEMPLATE_STORAGE}]: " INPUT_TPL_ST
    TEMPLATE_STORAGE="${INPUT_TPL_ST:-${TEMPLATE_STORAGE}}"
    read -rp "Network Bridge [${BRIDGE}]: " INPUT_BRIDGE
    BRIDGE="${INPUT_BRIDGE:-${BRIDGE}}"
else
    CTID="${DEFAULT_CTID}"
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

echo "Creating unprivileged LXC ${CTID} (${HOSTNAME}, ${CORES} vCPU, ${RAM}MB RAM, ${DISK}GB on ${STORAGE})..."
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

echo "Bootstrapping AuTHRity Runtime inside LXC ${CTID}..."
INSTALL_FLAGS="--plain-http"
if [[ -n "${TAG_ARG}" ]]; then
    INSTALL_FLAGS="${INSTALL_FLAGS} --tag ${TAG_ARG}"
fi

pct exec "${CTID}" -- bash -c "apt-get update -qq && apt-get install -y -qq curl ca-certificates >/dev/null && curl -fsSL '${INSTALL_URL}' | bash -s -- ${INSTALL_FLAGS}"

echo ""
echo "==================================================================="
echo "  AuTHRity 2.0 LXC ${CTID} (${HOSTNAME}) is ready!"
echo "  Web HMI:         http://${CT_IP:-<lxc-ip>}:3000  (admin / password)"
echo "  Controller Host: http://${CT_IP:-<lxc-ip>}:8080"
echo "  Update anytime:  pct exec ${CTID} -- authrity-update"
echo "  View logs:       pct exec ${CTID} -- journalctl -u authrity-hmi -f"
echo "==================================================================="
