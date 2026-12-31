@echo off
title Sqljpql Studio Windows Installer
color 0A
echo ============================================
echo   Sqljpql Installer Generator
echo ============================================
echo.

@echo off
cd /d "%~dp0"

if not exist scripts\windows_installer.ps1 (
    echo ❌ Error: scripts\windows_installer.ps1 no encontrado
    pause
    exit /b 1
)

if not exist target\release\sqljpql.exe (
    echo ⚠️ Advertencia: Ejecutable no encontrado
    echo Ejecute primero: cargo build --release
    pause
    exit /b 1
)

echo Generando instalador...
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\windows_installer.ps1

if %errorlevel% equ 0 (
    echo.
    echo ✅ Instalador generado exitosamente
    echo.
    echo Archivo generado: build\windows\sqljpql.zip
    echo.
    echo Ejecute el zip para instalar
) else (
    echo.
    echo ❌ Error en la generación
)

echo.
pause
