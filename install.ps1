# Instala TCode en Windows: baja el .exe de la última versión y lo deja en el PATH.
# Uso: irm https://raw.githubusercontent.com/DDREMARC/tcode-rs/main/install.ps1 | iex
$ErrorActionPreference = 'Stop'
$repo = 'DDREMARC/tcode-rs'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\tcode'
New-Item -ItemType Directory -Force -Path $dir | Out-Null

Write-Host 'Descargando TCode...'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$url = "https://github.com/$repo/releases/latest/download/TCode-windows-x64.exe"
Invoke-WebRequest -Uri $url -OutFile (Join-Path $dir 'tcode.exe') -UseBasicParsing

# PATH del usuario (sin permisos de administrador) y de esta terminal.
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (-not $userPath) { $userPath = '' }
if (($userPath -split ';') -notcontains $dir) {
    $newPath = (($userPath.TrimEnd(';') + ';' + $dir).TrimStart(';'))
    [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
}
if (($env:Path -split ';') -notcontains $dir) { $env:Path += ";$dir" }

Write-Host 'Listo. Escribe: tcode'
