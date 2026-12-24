@echo off
echo Stopping AuTHRity demo services...
taskkill /IM authrity-virtual-plant.exe /F >nul 2>&1
taskkill /IM authrity-hmi.exe /F >nul 2>&1
taskkill /IM authrity-apc-engine.exe /F >nul 2>&1
taskkill /IM controller_host.exe /F >nul 2>&1
taskkill /IM authrity-opcua-server.exe /F >nul 2>&1
echo Done.
pause
