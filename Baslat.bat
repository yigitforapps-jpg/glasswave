@echo off
setlocal
set "PATH=C:\mingw64\bin;%PATH%"
if exist "%~dp0target\release\glasswave.exe" (
    start "" "%~dp0target\release\glasswave.exe"
) else (
    cargo build --release
    if %errorlevel% equ 0 (
        start "" "%~dp0target\release\glasswave.exe"
    ) else (
        pause
    )
)
