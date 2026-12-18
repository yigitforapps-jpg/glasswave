@echo off
setlocal
if exist "%USERPROFILE%\.cargo\bin" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
if exist "C:\mingw64\bin" set "PATH=C:\mingw64\bin;%PATH%"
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
