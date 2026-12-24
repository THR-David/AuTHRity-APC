@echo off
setlocal
set "ROOT=%~dp0"

echo === AuTHRity 2.0 Runtime Demo Launcher ===
echo.

echo [1/4] Starting OPC UA Server...
start "AuTHRity OPC UA Server" /D "%ROOT%opcua_server" cmd /k "authrity-opcua-server.exe"

echo Waiting 3 seconds for OPC UA Server to initialize...
timeout /t 3 /nobreak >nul

echo [2/4] Starting Controller Host...
start "AuTHRity Controller Host" /D "%ROOT%controller_host" cmd /k "controller_host.exe"
timeout /t 1 /nobreak >nul

echo [3/4] Starting Web HMI...
start "AuTHRity Web HMI" /D "%ROOT%hmi" cmd /k "authrity-hmi.exe"

echo [4/4] Starting Virtual Plant...
start "AuTHRity Virtual Plant" /D "%ROOT%virtual_plant" cmd /k "authrity-virtual-plant.exe"

echo.
echo All services launched in separate windows:
echo   - Web HMI:         http://localhost:3000   (default login: admin / password)
echo   - Controller Host: http://127.0.0.1:8080
echo   - OPC UA Server:   opc.tcp://localhost:4855
echo.
echo Run stop-demo.bat to stop all services.
echo.
pause
