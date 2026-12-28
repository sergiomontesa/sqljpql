@echo off
setlocal
title SQL-JPQL Studio
cd /d "%~dp0"

echo Compilando sqljpql-app en modo release...
cargo build --release -p sqljpql-app
if errorlevel 1 (
    echo.
    echo Error al compilar sqljpql-app.
    pause
    exit /b 1
)

echo Lanzando sqljpql-app.exe...
start "" "%~dp0target\release\sqljpql-app.exe"
endlocal
