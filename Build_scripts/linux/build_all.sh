#!/bin/bash
set -euo pipefail

# Canonical Linux build script.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$REPO_ROOT"

CYAN='\033[0;36m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m'

echo -e "${CYAN}\n=== Building AuTHRity System (Linux) ===${NC}"

if [ ! -d "apc_engine" ] || [ ! -d "opcua_server" ]; then
	echo -e "${RED}ERROR: Must run from project root${NC}"
	exit 1
fi

echo -e "${YELLOW}\n--- Building Rust Services (Workspace) ---${NC}"
if cargo build --release \
	-p authrity-opcua-server \
	-p authrity-apc-engine \
	-p authrity-hmi \
	-p authrity-virtual-plant \
	-p controller_host; then
	echo -e "${GREEN}All Rust services built successfully${NC}"
else
	echo -e "${RED}Rust workspace build failed${NC}"
	exit 1
fi

echo -e "${YELLOW}\n--- Building HMI Frontend ---${NC}"
(
	cd "hmi/frontend" || exit
	if [ ! -d "node_modules" ]; then
		echo -e "${CYAN}Running npm install...${NC}"
		npm install
	fi
	if npm run build; then
		echo -e "${GREEN}HMI Frontend built successfully${NC}"
	else
		echo -e "${RED}HMI Frontend build failed${NC}"
		exit 1
	fi
)

echo -e "${CYAN}\n=== Build Summary ===${NC}"
echo -e "${GREEN}target/release/authrity-opcua-server${NC}"
echo -e "${GREEN}target/release/authrity-apc-engine${NC}"
echo -e "${GREEN}target/release/authrity-hmi${NC}"
echo -e "${GREEN}target/release/authrity-virtual-plant${NC}"
echo -e "${GREEN}target/release/controller_host${NC}"
echo -e "${GREEN}hmi/frontend/dist/${NC}"

echo -e "${CYAN}\nNext steps:${NC}"
echo "1. Run ./Build_scripts/linux/copy_portable.sh portable-linux to package everything"
echo "2. Run portable-linux/start_all.sh to launch"
