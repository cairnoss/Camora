param(
    [string]$BuildDirectory = $PSScriptRoot,
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Camora/bin'),
    [switch]$SkipPath,
    [switch]$SkipShortcut
)
$ErrorActionPreference = 'Stop'
if ($BuildDirectory -eq $PSScriptRoot -and !(Test-Path (Join-Path $BuildDirectory 'camora.exe'))) {
    $BuildDirectory = Join-Path $PSScriptRoot '../../dist'
}
$files = 'camora.exe', 'camora-desktop.exe', 'camora.ico', 'camora-desktop.pri', 'MainPage.xbf'
foreach ($name in $files) {
    $file = Join-Path $BuildDirectory $name
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing package file: $file" }
}
$Destination = (New-Item -ItemType Directory -Path $Destination -Force).FullName
Get-ChildItem -LiteralPath $BuildDirectory -File | Where-Object {
    $_.Name -in $files -or $_.Name -in 'createdump.exe','RestartAgent.exe' -or $_.Extension -in '.dll','.xbf','.pri','.json','.dat','.winmd','.bin','.mui'
} | Copy-Item -Destination $Destination -Force
Get-ChildItem -LiteralPath $BuildDirectory -Directory | Where-Object {
    $_.Name -in 'Assets','Microsoft.UI.Xaml' -or $_.Name -match '^[a-z]{2,3}(-[a-zA-Z0-9]+)*$'
} | Copy-Item -Destination $Destination -Recurse -Force
if (!$SkipShortcut) {
    $programs = [Environment]::GetFolderPath('Programs')
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut((Join-Path $programs 'Camora Desktop.lnk'))
    $shortcut.TargetPath = Join-Path $Destination 'camora-desktop.exe'
    $shortcut.WorkingDirectory = $Destination
    $shortcut.IconLocation = Join-Path $Destination 'camora.ico'
    $shortcut.Save()
}
if (!$SkipPath) {
    $path = [Environment]::GetEnvironmentVariable('Path','User')
    if (($path -split ';') -notcontains $Destination) {
        $updated = (@($path, $Destination) | Where-Object { $_ }) -join ';'
        [Environment]::SetEnvironmentVariable('Path', $updated, 'User')
    }
    if (($env:Path -split ';') -notcontains $Destination) { $env:Path += ";$Destination" }
}
Write-Output "Camora installed in $Destination"
Write-Output 'Run camora-desktop.exe or use camora.exe daemon start for CLI-only use.'
