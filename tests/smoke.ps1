param([string]$BuildDirectory = (Join-Path $PSScriptRoot '../target/debug'))
$ErrorActionPreference = 'Stop'
$binary = Join-Path $BuildDirectory 'camora.exe'
$null = Get-Item -LiteralPath $binary
$workspace = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$testDir = Join-Path $workspace ('.build/smoke-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $testDir -Force | Out-Null
$socket = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$socket.Start()
$port = $socket.LocalEndpoint.Port
$socket.Stop()
$env:CAMORA_CONFIG = Join-Path $testDir 'camora.toml'
$env:CAMORA_HOST = '127.0.0.1'
$env:CAMORA_PORT = $port
$env:CAMORA_API_TOKEN = [Guid]::NewGuid().ToString('N')
$env:CAMORA_SERVER_URL = $null
$base = "http://127.0.0.1:$port"
$apiHeaders = @{ Authorization = "Bearer $env:CAMORA_API_TOKEN" }

function Invoke-Camora {
    & $binary @args
    if ($LASTEXITCODE) { throw "Camora command failed: $args" }
}

function Wait-ForRoute([string]$id, [string]$expectedState = 'running') {
    for ($i = 0; $i -lt 25; $i++) {
        $status = Invoke-Camora status --json | Out-String | ConvertFrom-Json
        $worker = $status.workers."route/$id"
        if ($worker.state -eq $expectedState) { return $worker.pid }
        if ($worker.state -eq 'error') { throw "$id failed: $($worker.error)" }
        Start-Sleep -Milliseconds 300
    }
    throw "Timed out waiting for $id"
}

function Expect-Status([int]$code, [scriptblock]$request) {
    $status = try { (& $request).StatusCode }
        catch { if (-not $_.Exception.Response) { throw }; [int]$_.Exception.Response.StatusCode }
    if ($status -ne $code) { throw "Expected HTTP $code, got $status" }
}

try {
    Invoke-Camora daemon start
    Expect-Status 401 { Invoke-WebRequest -Uri "$base/api/v1/status" -TimeoutSec 8 -UseBasicParsing }
    Expect-Status 403 {
        Invoke-WebRequest -Uri "$base/api/v1/status" -Headers ($apiHeaders + @{ Origin = 'https://example.invalid' }) -TimeoutSec 8 -UseBasicParsing
    }
    $dashboard = Invoke-WebRequest -Uri $base -TimeoutSec 8 -UseBasicParsing
    if ($dashboard.Content -notmatch '<title>Camora') { throw 'Dashboard markup missing' }
    Expect-Status 200 { Invoke-WebRequest -Uri "$base/camora.js" -TimeoutSec 8 -UseBasicParsing }
    Expect-Status 200 { Invoke-WebRequest -Uri "$base/camora.css" -TimeoutSec 8 -UseBasicParsing }

    Invoke-Camora source add test-pattern --type test
    $duplicate = '{"action":"put_source","id":"test-pattern","source":{"kind":"camera","input":"different-camera"}}'
    Expect-Status 409 {
        Invoke-WebRequest -Uri "$base/api/v1/changes" -Method Post -Body $duplicate -ContentType 'application/json' -Headers ($apiHeaders + @{ 'Camora-Create-Only' = 'true' }) -TimeoutSec 8 -UseBasicParsing
    }
    $sources = Invoke-Camora source list | Out-String | ConvertFrom-Json
    if ($sources.'test-pattern'.kind -ne 'test') { throw 'Create-only request overwrote an existing source' }
    $recording = Join-Path $testDir 'sample.ts'
    Invoke-Camora output create recording --type file --destination $recording
    Invoke-Camora output create sink --type null
    Invoke-Camora route create record --source test-pattern --output recording --resolution 320x180 --fps 15
    Invoke-Camora route create discard --source test-pattern --output sink --resolution 320x180 --fps 15
    $null = Wait-ForRoute record
    $pidBefore = Wait-ForRoute discard
    $invalidChange = '{"action":"remove_source","id":"test-pattern"}'
    Expect-Status 400 {
        Invoke-WebRequest -Uri "$base/api/v1/changes" -Method Post -Body $invalidChange -ContentType 'application/json' -Headers $apiHeaders -TimeoutSec 8 -UseBasicParsing
    }
    $preview = Invoke-WebRequest -Uri "$base/api/v1/sources/test-pattern/snapshot" -Headers $apiHeaders -TimeoutSec 8 -UseBasicParsing
    if ($preview.Headers['Content-Type'] -ne 'image/jpeg' -or $preview.RawContentLength -lt 1000) { throw 'Invalid JPEG preview' }
    Invoke-Camora route disable record
    $probe = & ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height -of csv=p=0 $recording
    if ($LASTEXITCODE -or $probe -notcontains 'h264,320,180') { throw "Recording did not contain the expected video: $probe" }
    $pidAfter = Wait-ForRoute discard
    if ($pidBefore -ne $pidAfter) { throw 'Unchanged worker restarted' }

    $backup = Join-Path $testDir 'backup.json'
    Invoke-Camora config export $backup
    Invoke-Camora route remove discard
    Invoke-Camora config import $backup
    $null = Wait-ForRoute discard
    Invoke-Camora daemon restart
    $null = Wait-ForRoute discard
    $config = Invoke-Camora route list | Out-String | ConvertFrom-Json
    if ($config.record.enabled -or -not $config.discard.enabled) { throw 'Route state did not survive the daemon restart' }

    $clip = Join-Path $testDir 'short.mp4'
    & ffmpeg -hide_banner -loglevel error -f lavfi -i 'testsrc2=size=320x180:rate=30' -t 1 -c:v libx264 -threads 1 $clip
    if ($LASTEXITCODE) { throw 'Could not create the playback test clip' }
    Invoke-Camora source add looping --type file --path $clip
    Invoke-Camora source add once --type file --path $clip --no-loop
    Invoke-Camora output create loop-sink --type null
    Invoke-Camora output create once-sink --type null
    Invoke-Camora route create loop-playback --source looping --output loop-sink --resolution 320x180
    $loopPid = Wait-ForRoute loop-playback
    Invoke-Camora route create single-playback --source once --output once-sink --resolution 320x180
    $null = Wait-ForRoute single-playback completed
    Start-Sleep -Seconds 6
    $workers = (Invoke-Camora status --json | Out-String | ConvertFrom-Json).workers
    if ($workers.'route/loop-playback'.pid -ne $loopPid -or $workers.'route/loop-playback'.state -ne 'running') {
        throw 'Looping playback restarted or ended'
    }
    if ($workers.'route/single-playback'.state -ne 'completed' -or $workers.'route/single-playback'.pid) {
        throw 'Single playback restarted after completion'
    }

    $udpListener = [Net.Sockets.UdpClient]::new(0)
    $udpPort = $udpListener.Client.LocalEndPoint.Port
    $udpListener.Close()
    $destination = "udp://127.0.0.1:$udpPort"
    Invoke-Camora output create udp-test --type udp --destination $destination
    Invoke-Camora route create udp-playback --source test-pattern --output udp-test --resolution 320x180
    $udpPid = Wait-ForRoute udp-playback
    $viewer = "udp://0.0.0.0:$udpPort"
    $codec = & ffprobe -v error -rw_timeout 3000000 -analyzeduration 1000000 -select_streams v:0 -show_entries stream=codec_name -of csv=p=0 $viewer
    if ($LASTEXITCODE -or $codec -notcontains 'h264') { throw 'The playback address did not receive the UDP stream' }
    Invoke-Camora output create udp-test --type udp --destination $destination --playback-url $viewer
    if ((Wait-ForRoute udp-playback) -ne $udpPid) { throw 'Updating a playback URL restarted the media worker' }

    $hlsListener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $hlsListener.Start()
    $hlsPort = $hlsListener.LocalEndpoint.Port
    $hlsListener.Stop()
    $hlsUrl = "http://127.0.0.1:$hlsPort/smoke/index.m3u8"
    Invoke-Camora output create hls-test --type hls --destination $hlsUrl
    Invoke-Camora route create hls-playback --source test-pattern --output hls-test --resolution 320x180 --fps 15
    $null = Wait-ForRoute hls-playback
    $playlistReady = $false
    for ($i = 0; $i -lt 30; $i++) {
        try {
            $playlist = Invoke-WebRequest -Uri $hlsUrl -TimeoutSec 4 -UseBasicParsing
            $playlistText = if ($playlist.Content -is [byte[]]) { [Text.Encoding]::UTF8.GetString($playlist.Content) } else { [string]$playlist.Content }
            if ($playlist.StatusCode -eq 200 -and $playlistText -match '#EXTM3U' -and $playlistText -match '\.ts') {
                $playlistReady = $true
                break
            }
        } catch { }
        Start-Sleep -Milliseconds 350
    }
    if (-not $playlistReady) { throw 'The local HLS server did not publish a live playlist with segments' }
    $hlsCodec = & ffprobe -v error -analyzeduration 2000000 -select_streams v:0 -show_entries stream=codec_name -of csv=p=0 $hlsUrl
    if ($LASTEXITCODE -or $hlsCodec -notcontains 'h264') { throw "ffprobe could not read H.264 from the local HLS stream: $hlsCodec" }
    Invoke-Camora route disable hls-playback
    Start-Sleep -Milliseconds 500
    $hlsStatus = Invoke-Camora status --json | Out-String | ConvertFrom-Json
    if (-not ($hlsStatus.services | Where-Object { $_.name -eq 'Local HLS' -and $_.state -eq 'idle' })) {
        throw 'Local HLS service did not return to idle after disabling route'
    }
    Write-Output 'Camora end-to-end smoke checks passed.'
} finally {
    $null = & $binary daemon stop 2>$null
}
