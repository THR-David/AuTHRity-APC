#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LOG_DIR="${ROOT_DIR}/logs"
mkdir -p "${LOG_DIR}"

PIDS=()

cleanup() {
    echo ""
    echo "Stopping AuTHRity demo services..."
    for pid in "${PIDS[@]:-}"; do
        if kill -0 "$pid" 2>/dev/null; then
            kill "$pid" 2>/dev/null || true
        fi
    done
    wait 2>/dev/null || true
    echo "All services stopped."
}
trap cleanup INT TERM EXIT

start_service() {
    local name="$1"
    local dir="$2"
    local bin="$3"
    local log_file="${LOG_DIR}/${name}.log"

    echo "Starting ${name} -> ${log_file}"
    (cd "${ROOT_DIR}/${dir}" && exec "./${bin}") >"${log_file}" 2>&1 &
    PIDS+=("$!")
}

echo "=== AuTHRity 2.0 Runtime Demo Launcher ==="

# 1. Start OPC UA Server first and wait until port 9090 is accepting connections
start_service "opcua_server" "opcua_server" "authrity-opcua-server"

echo -n "Waiting for OPC UA Server (port 9090)..."
for _ in $(seq 1 30); do
    if (echo > /dev/tcp/127.0.0.1/9090) >/dev/null 2>&1; then
        echo " ready."
        break
    fi
    sleep 0.5
    echo -n "."
done

# 2. Start Controller Host, HMI, and Virtual Plant
start_service "controller_host" "controller_host" "controller_host"
sleep 1
start_service "hmi" "hmi" "authrity-hmi"
start_service "virtual_plant" "virtual_plant" "authrity-virtual-plant"

echo ""
echo "All services started:"
echo "  - Web HMI:         http://localhost:3000   (default login: admin / password)"
echo "  - Controller Host: http://127.0.0.1:8080"
echo "  - OPC UA Server:   opc.tcp://localhost:4855 (Hot-Reload API: http://127.0.0.1:9090)"
echo "  - Logs:            ${LOG_DIR}/"
echo ""
echo "Streaming live logs below. Press Ctrl+C to stop all services."
echo "-------------------------------------------------------------------"

tail -n 20 -f \
    "${LOG_DIR}/opcua_server.log" \
    "${LOG_DIR}/controller_host.log" \
    "${LOG_DIR}/hmi.log" \
    "${LOG_DIR}/virtual_plant.log"
