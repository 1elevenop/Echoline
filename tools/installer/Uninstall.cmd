@echo off
rem Double-click to uninstall Echoline. Asks for Administrator rights.
net session >nul 2>&1
if %errorlevel% neq 0 (
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)
if exist "%ProgramFiles%\Echoline\Uninstall.ps1" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%ProgramFiles%\Echoline\Uninstall.ps1"
) else (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0Uninstall.ps1"
)
echo.
pause
