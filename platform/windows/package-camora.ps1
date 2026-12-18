param(
    [Parameter(Mandatory)] [string]$Ffmpeg,
    [Parameter(Mandatory)] [string]$MediaMtx,
    [Parameter(Mandatory)] [string]$RuntimeNotices,
    [string]$Camora = (Join-Path $PSScriptRoot '../../target/release/camora.exe'),
    [string]$Output = (Join-Path $PSScriptRoot '../../dist/camora.exe'),
    [string]$Desktop = (Join-Path $PSScriptRoot '../../target/winui-release/camora-desktop.exe'),
    [string]$Wix = (Join-Path $PSScriptRoot '../../.build/wix/wix.exe'),
    [switch]$IncludeZip
)
$ErrorActionPreference = 'Stop'
foreach ($file in @($Ffmpeg, $MediaMtx, $RuntimeNotices, $Camora, $Desktop)) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Bundle input not found: $file" }
}
& $Camora bundle --ffmpeg $Ffmpeg --mediamtx $MediaMtx --notices $RuntimeNotices --output $Output
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Get-Item -LiteralPath $Output
$directory = Split-Path -Parent (Resolve-Path $Output).Path
$winui = Split-Path -Parent (Resolve-Path $Desktop).Path
foreach ($file in 'camora-desktop.pri','MainPage.xbf','MainWindow.xbf','App.xbf','camora-desktop.dll') {
    if (!(Test-Path (Join-Path $winui $file))) { throw "Missing WinUI resource: $file. Use dotnet build -c Release." }
}
$payload = Get-ChildItem -LiteralPath $winui -Exclude '*.pdb','camora.exe'
$payload | Copy-Item -Destination $directory -Recurse -Force
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'install-camora.ps1') -Destination $directory -Force
Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../../assets/branding/camora.ico') -Destination $directory -Force
if ($IncludeZip) {
    Compress-Archive -LiteralPath (@($Output, (Join-Path $directory 'camora.ico')) + $payload.FullName) -DestinationPath (Join-Path $directory 'Camora-Windows-x64.zip') -Force
}
$version = & $Camora version
if ($LASTEXITCODE -or $version -notmatch '^Camora (\d+\.\d+\.\d+)$') { throw "Invalid version: $version" }
$msi = Join-Path $directory 'Camora-Windows-x64.msi'
$ffmpegHash = (Get-FileHash -LiteralPath $Ffmpeg).Hash.ToLowerInvariant()
$mediaMtxHash = (Get-FileHash -LiteralPath $MediaMtx).Hash.ToLowerInvariant()
& $Wix build (Join-Path $PSScriptRoot 'Camora.wxs') -arch x64 -d "Version=$($Matches[1])" -d "Payload=$directory" -d "WinUI=$winui" -d "FfmpegHash=$ffmpegHash" -d "MediaMtxHash=$mediaMtxHash" -pdbtype none -intermediateFolder (Join-Path $PSScriptRoot '../../.build/msi-obj') -o $msi
if ($LASTEXITCODE) { throw "MSI build failed: $LASTEXITCODE" }
Get-FileHash -LiteralPath $msi
