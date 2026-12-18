param([string]$BuildDirectory = (Join-Path $PSScriptRoot '../dist'), [switch]$TestControls)
$ErrorActionPreference = 'Stop'
$cli = (Resolve-Path (Join-Path $BuildDirectory 'camora.exe')).Path
$desktop = (Resolve-Path (Join-Path $BuildDirectory 'camora-desktop.exe')).Path
$profileDir = Join-Path $PSScriptRoot ("../.build/desktop-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $profileDir | Out-Null
$env:CAMORA_CONFIG = Join-Path $profileDir 'camora.toml'
$env:CAMORA_HOST = '127.0.0.1'
$env:CAMORA_SERVER_URL = $null
$env:CAMORA_API_TOKEN = [Guid]::NewGuid().ToString('N')
$socket = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$socket.Start()
$env:CAMORA_PORT = $socket.LocalEndpoint.Port
$socket.Stop()
$window = $null
$passed = $false
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class CamoraTrayTest {
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern IntPtr FindWindowExW(IntPtr parent, IntPtr after, IntPtr cls, IntPtr name);
    [DllImport("user32.dll")] static extern IntPtr SendMessageW(IntPtr hwnd, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] static extern uint GetMenuItemID(IntPtr menu, int index);
    public static uint ExitCommand(IntPtr owner) {
        uint pid;
        uint thread = GetWindowThreadProcessId(owner, out pid);
        IntPtr popup = IntPtr.Zero;
        // #32768 is the system popup menu class. Only inspect the isolated test thread.
        while ((popup = FindWindowExW(IntPtr.Zero, popup, new IntPtr(32768), IntPtr.Zero)) != IntPtr.Zero) {
            if (GetWindowThreadProcessId(popup, out pid) != thread || !IsWindowVisible(popup)) continue;
            var menu = SendMessageW(popup, 0x1e1, IntPtr.Zero, IntPtr.Zero); // MN_GETHMENU
            if (menu != IntPtr.Zero) return GetMenuItemID(menu, 2);
        }
        return 0;
    }
}
'@
function Wait-CamoraWindow([bool]$Visible) {
    foreach ($attempt in 1..40) {
        if ($window.HasExited) { throw 'Camora exited instead of hiding in the tray' }
        if ([CamoraTrayTest]::IsWindowVisible($handle) -eq $Visible) { return }
        Start-Sleep -Milliseconds 250
    }
    throw "Camora visibility did not change to $Visible"
}
function Invoke-CamoraUi([string[]]$Options) {
    & winapp ui @Options -a $window.Id
    if ($LASTEXITCODE) { throw "WinUI check failed: $Options" }
}
function Wait-CamoraState([scriptblock]$Condition) {
    foreach ($attempt in 1..30) {
        $status = Invoke-RestMethod "http://127.0.0.1:$env:CAMORA_PORT/api/v1/status" -Headers @{Authorization="Bearer $env:CAMORA_API_TOKEN"}
        if (& $Condition $status) { return }
        Start-Sleep -Milliseconds 500
    }
    throw "Timed out waiting for $Condition"
}
try {
    $window = Start-Process -FilePath $desktop -PassThru
    $ready = $false
    foreach ($attempt in 1..90) {
        Start-Sleep -Milliseconds 500
        $window.Refresh()
        if ($window.HasExited) { throw "Desktop exited with code $($window.ExitCode)" }
        if ($window.MainWindowHandle -eq 0) { continue }
        try {
            $null = Invoke-RestMethod "http://127.0.0.1:$env:CAMORA_PORT/api/v1/status" -Headers @{Authorization="Bearer $env:CAMORA_API_TOKEN"} -TimeoutSec 2
            $ready = $true
            break
        } catch { continue }
    }
    if (!$ready) { throw 'Desktop did not start the engine in time' }
    if ($TestControls) {
        Invoke-CamoraUi @('wait-for','Test','--timeout','20000')
        Invoke-CamoraUi @('invoke','Test')
        Wait-CamoraState { param($s) $s.sources -eq 1 }
        foreach ($section in 'Outputs','Routes') {
            Invoke-CamoraUi @('invoke',$section,'--type','ListItem')
            Start-Sleep -Milliseconds 750
            Invoke-CamoraUi @('invoke','Add')
            Start-Sleep -Seconds 1
            Invoke-CamoraUi @('invoke','Save')
            Wait-CamoraState { param($s) $s.$section -eq 1 }
        }
        Wait-CamoraState { param($s) $s.workers.'route/route'.state -eq 'running' }
        Invoke-CamoraUi @('invoke','Pause')
        Start-Sleep -Seconds 2
        Invoke-CamoraUi @('invoke','Resume')
        Wait-CamoraState { param($s) $s.workers.'route/route'.state -eq 'running' }
        Invoke-CamoraUi @('invoke','Overview','--type','ListItem')
        Invoke-CamoraUi @('invoke','Snapshot')
        Start-Sleep -Seconds 3
        Invoke-CamoraUi @('screenshot','-o',(Join-Path $profileDir 'preview.png'))
    }
    if (!$TestControls) {
        & $cli source add test-pattern --type test
        if ($LASTEXITCODE) { throw 'Could not add test source' }
        & $cli output create discard --type null
        if ($LASTEXITCODE) { throw 'Could not add discard output' }
        & $cli route create route --source test-pattern --output discard
        if ($LASTEXITCODE) { throw 'Could not add test route' }
        Wait-CamoraState { param($s) $s.workers.'route/route'.state -eq 'running' }
    }
    & $cli daemon start
    if ($LASTEXITCODE) { throw 'Could not reuse the running engine' }
    $handle = $window.MainWindowHandle
    if (!$window.CloseMainWindow()) { throw 'Unable to close the Camora window' }
    Wait-CamoraWindow $false
    $status = & $cli status --json | Out-String | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Engine exited on hide' }
    $daemon = Get-Process -Id ($status.services | Where-Object name -eq 'Camora daemon').pid
    $worker = Get-Process -Id $status.workers.'route/route'.pid
    Write-Output 'Desktop hidden and engine still running.'
    $second = Start-Process -FilePath $desktop -PassThru
    if (!$second.WaitForExit(15000)) { throw 'Second launch created another desktop instance' }
    Wait-CamoraWindow $true
    $window.Refresh()
    if (!$window.CloseMainWindow()) { throw 'Unable to hide the restored window' }
    Wait-CamoraWindow $false
    # Deliver Explorer's version 4 selection and menu callbacks to this test window only.
    $null = [CamoraTrayTest]::PostMessageW($handle, 0x8047, 0, 0x10400)
    Wait-CamoraWindow $true
    $window.Refresh()
    if (!$window.CloseMainWindow()) { throw 'Unable to hide after tray activation' }
    Wait-CamoraWindow $false
    Write-Output 'Relaunch and tray restore passed.'
    $null = [CamoraTrayTest]::PostMessageW($handle, 0x8047, 0, 0x1007b)
    foreach ($attempt in 1..40) {
        Start-Sleep -Milliseconds 50
        $command = [CamoraTrayTest]::ExitCommand($handle)
        if ($command) { break }
    }
    if ($command -ne 0x7142) { throw "Tray menu missing Exit command ($command)" }
    # Close the popup and deliver its WM_COMMAND directly, without sending global input.
    $null = [CamoraTrayTest]::PostMessageW($handle, 0x1f, 0, 0)
    $null = [CamoraTrayTest]::PostMessageW($handle, 0x111, $command, 0)
    if (!$window.WaitForExit(35000)) { throw 'Tray Exit did not close Desktop' }
    if (!$daemon.HasExited) { throw 'Tray Exit left the daemon running' }
    if (!$worker.HasExited) { throw 'Tray Exit left a video worker running' }
    $passed = $true
    Write-Output 'Tray Exit stopped Desktop and the local engine.'
} finally {
    if (!$passed) {
        if ($window -and !$window.HasExited) { $window.Kill() }
        & $cli daemon stop
    }
}
