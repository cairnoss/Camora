param(
    [string]$BuildDirectory = (Join-Path $PSScriptRoot '../../dist'),
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Camora/bin')
)
$ErrorActionPreference = 'Stop'
$binary = Join-Path $BuildDirectory 'camora.exe'
if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) { throw "Camora package file missing: $binary" }
New-Item -ItemType Directory -Path $Destination -Force | Out-Null
Copy-Item -LiteralPath $binary -Destination $Destination
Write-Output "Camora installed in $Destination"
Write-Output 'Run camora.exe desktop to start Camora and open the native controls.'
Write-Output 'To enable Windows 11 virtual cameras, run camora.exe camera install once from an Administrator PowerShell.'
