@echo off
setlocal
pwsh -NoProfile -File "%~dp0scripts\clean-build.ps1" -Apply -Confirm
set "cleanup_exit=%errorlevel%"
pause
exit /b %cleanup_exit%
