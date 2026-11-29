param(
    [string]$Binary = (Join-Path $PSScriptRoot '../dist/camora.exe'),
    [string]$Probe = (Get-Command ffprobe -ErrorAction Stop).Source
)
$ErrorActionPreference = 'Stop'
$binaryPath = (Resolve-Path -LiteralPath $Binary).Path
$probePath = (Resolve-Path -LiteralPath $Probe).Path
$workspace = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$directory = Join-Path $workspace ('.build/bundle-test-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $directory | Out-Null
Copy-Item -LiteralPath $binaryPath -Destination $directory
$exe = Join-Path $directory 'camora.exe'

function Free-Port {
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = $listener.LocalEndpoint.Port
    $listener.Stop()
    $port
}

function Invoke-Camora {
    & $exe @args
    if ($LASTEXITCODE) { throw "Camora command failed: $args" }
}

function Get-CamoraStatus {
    Invoke-Camora status --json | Out-String | ConvertFrom-Json
}

function Wait-ForState([scriptblock]$condition) {
    for ($i = 0; $i -lt 30; $i++) {
        $status = Get-CamoraStatus
        if (& $condition $status) { return $status }
        Start-Sleep -Milliseconds 350
    }
    $status | ConvertTo-Json -Depth 6 | Write-Output
    throw 'The bundled Camora runtime did not reach the expected state'
}

$env:CAMORA_PORT = Free-Port
$env:CAMORA_HOST = '127.0.0.1'
$env:CAMORA_CONFIG = Join-Path $directory 'profile/camora.toml'
$env:CAMORA_API_TOKEN = (New-Guid).ToString('N')
$env:CAMORA_SERVER_URL = $null
$env:CAMORA_FFMPEG_PATH = $null
$env:CAMORA_MEDIAMTX_PATH = $null
$env:PATH = Join-Path $env:SystemRoot 'System32'
$mediaPort = Free-Port
$serviceName = "Local RTSP on 127.0.0.1:$mediaPort"

$started = $false
try {
    Invoke-Camora daemon start
    $started = $true
    $initial = Get-CamoraStatus
    if (-not ($initial.services | Where-Object { $_.name -eq 'Media engine' -and $_.state -eq 'ready' -and $_.detail -eq 'Bundled FFmpeg' })) {
        throw 'The isolated daemon did not use bundled FFmpeg'
    }
    Invoke-Camora source add test-pattern --type test
    Invoke-Camora output create local-stream --type rtsp --destination "rtsp://127.0.0.1:$mediaPort/check"
    Invoke-Camora route create loopback --source test-pattern --output local-stream --resolution 320x180 --fps 15
    $status = Wait-ForState {
        param($status)
        $status.workers.'route/loopback'.state -eq 'running' -and
            [bool]($status.services | Where-Object { $_.name -eq $serviceName -and $_.state -eq 'running' -and $_.pid })
    }
    $listener = $status.services | Where-Object name -eq $serviceName
    $codec = & $probePath -v error -rtsp_transport tcp -timeout 5000000 -analyzeduration 1000000 -select_streams v:0 -show_entries stream=codec_name -of csv=p=0 "rtsp://127.0.0.1:$mediaPort/check"
    if ($LASTEXITCODE -or $codec -notcontains 'h264') { throw 'The bundled RTSP service did not deliver the test stream' }
    Invoke-Camora route disable loopback
    $null = Wait-ForState {
        param($status)
        [bool]($status.services | Where-Object { $_.name -eq 'Local RTSP' -and $_.state -eq 'idle' })
    }
    if (Get-Process -Id $listener.pid -ErrorAction SilentlyContinue) { throw 'The unused local RTSP listener is still running' }

    Invoke-Camora output create local-stream --type rtsp --destination "rtsp://localhost:$mediaPort/check"
    Invoke-Camora route enable loopback
    $status = Wait-ForState {
        param($status)
        $status.workers.'route/loopback'.state -eq 'running' -and
            [bool]($status.services | Where-Object { $_.name -eq $serviceName -and $_.state -eq 'running' -and $_.pid })
    }
    $listener = $status.services | Where-Object name -eq $serviceName
    Invoke-Camora daemon stop
    $started = $false
    $process = Get-Process -Id $listener.pid -ErrorAction SilentlyContinue
    if ($process -and -not $process.WaitForExit(5000)) { throw 'The local RTSP listener survived daemon shutdown' }
    Write-Output 'Single-executable Camora bundle checks passed.'
} finally {
    if ($started) {
        try { $null = & $exe daemon stop 2>$null } catch { }
    }
}
