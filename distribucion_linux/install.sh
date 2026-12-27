#!/bin/bash
# Script de instalación para Linux

echo "=== Instalador SQL ↔ JPQL Studio para Linux ==="
echo ""

# Directorio de instalación por defecto
defaultPath="$HOME/apps/sqljpql"
read -p "Directorio de instalación [$defaultPath]" installPath

if [ -z "$installPath" ]; then
    installPath="$defaultPath"
fi

# Crear directorio si no existe
if [ ! -d "$installPath" ]; then
    mkdir -p "$installPath"
    echo "Directorio creado: $installPath"
fi

# Note: Para Linux, se recomienda compilar localmente o usar cargo run
# El ejecutable actual está compilado para Windows (target\release\sqljpql-app.exe)
echo "Script de instalación para Linux creado"
echo "Para ejecutar en Linux, use: cargo run --release -p sqljpql-app"
EOF
chmod +x distribucion_linux/install.sh
Write-Host "Script Linux creado"