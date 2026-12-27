# Script de instalación para Windows PowerShell
Write-Host "=== Instalador SQL ↔ JPQL Studio para Windows ===" -ForegroundColor Green
Write-Host ""

# Directorio de instalación por defecto
$defaultPath = "$env:USERPROFILE\Apps\sqljpql"
Read-Host "Directorio de instalación [$defaultPath]" -Path installPath

if ([string]::IsNullOrWhiteSpace($installPath)) {
    $installPath = $defaultPath
}

# Crear directorio si no existe
if (-Not (Test-Path $installPath)) {
    New-Item -ItemType Directory -Path $installPath -Force | Out-Null
    Write-Host "Directorio creado: $installPath" -ForegroundColor Cyan
}

# Copiar el ejecutable
$sourceExe = "C:\Desarrollo\Proyectos-Home\java\sqljpql\target\release\sqljpql-app.exe"
$destExe = Join-Path $installPath "sqljpql-app.exe"

if (Test-Path $sourceExe) {
    Copy-Item -Path $sourceExe -Destination $destExe -Force
    Write-Host "Ejecutable copiado: $destExe" -ForegroundColor Green
} else {
    Write-Error "No se encontró el ejecutable en: $sourceExe"
    exit 1
}

# Crear acceso directo en el escritorio
$shortcutPath = "$env:USERPROFILE\Desktop\SQL↔JPQL Studio.lnk"
$wshShell = New-Object -ComObject WScript.Shell
$shortcut = $wshShell.CreateShortcut($shortcutPath)
$shortcut.TargetPath = $destExe
$shortcut.WorkingDirectory = $installPath
$shortcut.Save()

Write-Host "Acceso directo creado en el Escritorio" -ForegroundColor Cyan
Write-Host ""
Write-Host "=== Instalación completada ===" -ForegroundColor Green
Write-Host "Puede ejecutar la aplicación desde: $destExe" -ForegroundColor Yellow