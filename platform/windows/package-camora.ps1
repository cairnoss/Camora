param(
    [Parameter(Mandatory)] [string]$Ffmpeg,
    [Parameter(Mandatory)] [string]$MediaMtx,
    [Parameter(Mandatory)] [string]$RuntimeNotices,
    [string]$Camora = (Join-Path $PSScriptRoot '../../target/release/camora.exe'),
    [string]$Output = (Join-Path $PSScriptRoot '../../dist/camora.exe')
)
$ErrorActionPreference = 'Stop'
foreach ($file in @($Ffmpeg, $MediaMtx, $RuntimeNotices, $Camora)) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Bundle input not found: $file" }
}
& $Camora bundle --ffmpeg $Ffmpeg --mediamtx $MediaMtx --notices $RuntimeNotices --output $Output
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Get-Item -LiteralPath $Output
