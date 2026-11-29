param(
    [string]$Server = $env:CAMORA_SERVER_URL
)
$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Net.Http
[Windows.Forms.Application]::EnableVisualStyles()

if (-not $Server) {
    $camoraHost = if ($env:CAMORA_HOST) { $env:CAMORA_HOST } else { '127.0.0.1' }
    if ($camoraHost -eq '0.0.0.0') { $camoraHost = '127.0.0.1' }
    if ($camoraHost -eq '::') { $camoraHost = '::1' }
    if ($camoraHost.Contains(':')) { $camoraHost = "[$camoraHost]" }
    $camoraPort = if ($env:CAMORA_PORT) { $env:CAMORA_PORT } else { 8765 }
    $Server = "http://${camoraHost}:${camoraPort}"
}
$uri = [Uri]$Server
if ($uri.Scheme -notin 'http', 'https' -or $uri.UserInfo -or $uri.Query -or $uri.Fragment) {
    throw 'Use an HTTP or HTTPS Camora server URL without credentials, query or fragment.'
}

$handler = [Net.Http.HttpClientHandler]::new()
$handler.AllowAutoRedirect = $false
$api = [Net.Http.HttpClient]::new($handler)
$api.BaseAddress = [Uri]($Server.TrimEnd('/') + '/api/v1/')
$api.Timeout = [TimeSpan]::FromSeconds(3)
if ($env:CAMORA_API_TOKEN) {
    $api.DefaultRequestHeaders.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer', $env:CAMORA_API_TOKEN)
}

$window = New-Object Windows.Forms.Form
$window.Text = 'Camora'
$window.StartPosition = 'CenterScreen'
$window.ClientSize = [Drawing.Size]::new(820, 490)
$window.MinimumSize = [Drawing.Size]::new(600, 350)
$window.Font = [Drawing.Font]::new('Segoe UI', 10)
$iconPath = Join-Path $PSScriptRoot 'camora.ico'
if (-not (Test-Path -LiteralPath $iconPath)) {
    $iconPath = Join-Path $PSScriptRoot '../../assets/branding/camora.ico'
}
if (Test-Path -LiteralPath $iconPath) {
    $window.Icon = [Drawing.Icon]::new($iconPath)
}

$heading = New-Object Windows.Forms.Label
$heading.Text = 'Camora'
$heading.Font = [Drawing.Font]::new('Segoe UI', 21, [Drawing.FontStyle]::Bold)
$heading.AutoSize = $true
$heading.Location = [Drawing.Point]::new(15, 13)

$summary = New-Object Windows.Forms.Label
$summary.Text = 'Connecting to the daemon'
$summary.AutoEllipsis = $true
$summary.SetBounds(18, 61, 770, 26)
$summary.Anchor = 'Top, Left, Right'

$routes = New-Object Windows.Forms.ListView
$routes.View = 'Details'
$routes.FullRowSelect = $true
$routes.HideSelection = $false
$routes.MultiSelect = $false
$routes.Dock = 'Fill'
foreach ($column in @(@('Route', 175), @('Source', 160), @('Output', 160), @('State', 140))) {
    $null = $routes.Columns.Add([string]$column[0], [int]$column[1])
}

$cameras = New-Object Windows.Forms.ListView
$cameras.View = 'Details'
$cameras.FullRowSelect = $true
$cameras.HideSelection = $false
$cameras.MultiSelect = $false
$cameras.Dock = 'Fill'
foreach ($column in @(@('Camera', 130), @('Display name', 175), @('Device', 100), @('Source', 120), @('Format', 135), @('State', 105))) {
    $null = $cameras.Columns.Add([string]$column[0], [int]$column[1])
}

$services = New-Object Windows.Forms.ListView
$services.View = 'Details'
$services.Dock = 'Fill'
$services.FullRowSelect = $true
foreach ($column in @(@('Service', 195), @('Status', 100), @('Details', 365), @('Process ID', 90))) {
    $null = $services.Columns.Add([string]$column[0], [int]$column[1])
}
$tabs = New-Object Windows.Forms.TabControl
$tabs.SetBounds(18, 96, 784, 332)
$tabs.Anchor = 'Top, Bottom, Left, Right'
$routeTab = [Windows.Forms.TabPage]::new('Routes')
$cameraTab = [Windows.Forms.TabPage]::new('Virtual cameras')
$serviceTab = [Windows.Forms.TabPage]::new('Services')
$routeTab.Controls.Add($routes)
$cameraTab.Controls.Add($cameras)
$serviceTab.Controls.Add($services)
$tabs.TabPages.AddRange(@($routeTab, $cameraTab, $serviceTab))

$toggle = New-Object Windows.Forms.Button
$toggle.Text = 'Pause'
$toggle.Enabled = $false
$toggle.SetBounds(18, 442, 108, 32)
$toggle.Anchor = 'Left, Bottom'

$dashboard = New-Object Windows.Forms.Button
$dashboard.Text = 'Open dashboard'
$dashboard.SetBounds(137, 442, 146, 32)
$dashboard.Anchor = 'Left, Bottom'
$dashboard.Add_Click({ Start-Process $uri.AbsoluteUri })
$window.Controls.AddRange(@($heading, $summary, $tabs, $toggle, $dashboard))

function Update-Selection {
    if ($tabs.SelectedTab -eq $routeTab) {
        $toggle.Enabled = $routes.SelectedItems.Count -eq 1 -and -not $script:pendingChange
        if ($routes.SelectedItems.Count -eq 1) {
            $toggle.Text = if ($routes.SelectedItems[0].Tag) { 'Pause' } else { 'Resume' }
        }
    } elseif ($tabs.SelectedTab -eq $cameraTab) {
        $toggle.Enabled = $cameras.SelectedItems.Count -eq 1 -and -not $script:pendingChange
        if ($cameras.SelectedItems.Count -eq 1) {
            $toggle.Text = if ($cameras.SelectedItems[0].Tag) { 'Pause' } else { 'Resume' }
        }
    } else {
        $toggle.Enabled = $false
    }
}
$routes.Add_SelectedIndexChanged({ Update-Selection })
$cameras.Add_SelectedIndexChanged({ Update-Selection })
$tabs.Add_SelectedIndexChanged({ Update-Selection })
$script:serviceSignature = $null
$script:pendingChange = $null
$script:pendingStatus = $null
$script:pendingConfig = $null

$toggle.Add_Click({
    if (-not $toggle.Enabled) { return }
    $action = if ($tabs.SelectedTab -eq $cameraTab) { 'set_camera_enabled' } else { 'set_route_enabled' }
    $item = if ($tabs.SelectedTab -eq $cameraTab) { $cameras.SelectedItems[0] } else { $routes.SelectedItems[0] }
    $json = @{ action = $action; id = $item.Name; enabled = (-not $item.Tag) } | ConvertTo-Json -Compress
    $content = [Net.Http.StringContent]::new($json, [Text.Encoding]::UTF8, 'application/json')
    $script:pendingChange = $api.PostAsync('changes', $content)
    Update-Selection
})

function Render-Status($status, $config) {
    $signature = ConvertTo-Json -InputObject $status.services -Compress
    if ($script:serviceSignature -ne $signature) {
        $services.BeginUpdate()
        try {
            $services.Items.Clear()
            foreach ($service in $status.services) {
                if (-not $service) { continue }
                $item = [Windows.Forms.ListViewItem]::new([string]$service.name)
                foreach ($field in @($service.state, $service.detail, [string]$service.pid)) {
                    $null = $item.SubItems.Add([string]$field)
                }
                $null = $services.Items.Add($item)
            }
            $script:serviceSignature = $signature
        } finally { $services.EndUpdate() }
    }
    $summary.Text = "Daemon online  |  $($status.sources) sources  |  $($status.outputs) outputs  |  $($status.cameras) virtual cameras"
    $entries = @($config.routes.PSObject.Properties)
    $unchanged = $routes.Items.Count -eq $entries.Count
    if ($unchanged) {
        foreach ($entry in $entries) {
            $item = $routes.Items[$entry.Name]
            $key = 'route/' + $entry.Name
            $worker = $status.workers.$key
            $routeState = if ($worker) { $worker.state } elseif ($entry.Value.enabled) { 'starting' } else { 'paused' }
            if (-not $item -or $item.Tag -ne $entry.Value.enabled -or
                $item.SubItems[1].Text -cne $entry.Value.source -or
                $item.SubItems[2].Text -cne $entry.Value.output -or $item.SubItems[3].Text -cne $routeState) {
                $unchanged = $false
                break
            }
        }
    }
    if (-not $unchanged) {
        $selected = if ($routes.SelectedItems.Count) { $routes.SelectedItems[0].Name }
        $routes.BeginUpdate()
        try {
            $routes.Items.Clear()
            foreach ($entry in $entries) {
                $route = $entry.Value
                $item = [Windows.Forms.ListViewItem]::new($entry.Name)
                $item.Name = $entry.Name
                $item.Tag = [bool]$route.enabled
                $key = 'route/' + $entry.Name
                $worker = $status.workers.$key
                $routeState = if ($worker) { $worker.state } elseif ($route.enabled) { 'starting' } else { 'paused' }
                foreach ($field in @($route.source, $route.output, $routeState)) { $null = $item.SubItems.Add($field) }
                $null = $routes.Items.Add($item)
                if ($selected -ceq $item.Name) { $item.Selected = $true }
            }
        } finally { $routes.EndUpdate() }
        Update-Selection
    }
    $cameraEntries = if ($config.cameras) { @($config.cameras.PSObject.Properties) } else { @() }
    $camerasUnchanged = $cameras.Items.Count -eq $cameraEntries.Count
    if ($camerasUnchanged) {
        for ($i = 0; $i -lt $cameraEntries.Count; $i++) {
            $entry = $cameraEntries[$i]
            $cam = $entry.Value
            $item = $cameras.Items[$entry.Name]
            $displayName = if ($cam.display_name) { [string]$cam.display_name } elseif ($cameraEntries.Count -eq 1) { 'Camora Virtual Camera' } else { "Camora Virtual Camera $($i + 1)" }
            $format = "$($cam.video.width) x $($cam.video.height) @ $($cam.video.fps) fps"
            $key = 'camera/' + $entry.Name
            $worker = $status.workers.$key
            $camState = if ($worker) { $worker.state } elseif ($cam.enabled) { 'starting' } else { 'paused' }
            if (-not $item -or $item.Tag -ne [bool]$cam.enabled -or
                $item.SubItems[1].Text -cne $displayName -or
                $item.SubItems[2].Text -cne $cam.device -or
                $item.SubItems[3].Text -cne $cam.source -or
                $item.SubItems[4].Text -cne $format -or
                $item.SubItems[5].Text -cne $camState) {
                $camerasUnchanged = $false
                break
            }
        }
    }
    if (-not $camerasUnchanged) {
        $selectedCamera = if ($cameras.SelectedItems.Count) { $cameras.SelectedItems[0].Name }
        $cameras.BeginUpdate()
        try {
            $cameras.Items.Clear()
            for ($i = 0; $i -lt $cameraEntries.Count; $i++) {
                $entry = $cameraEntries[$i]
                $cam = $entry.Value
                $item = [Windows.Forms.ListViewItem]::new($entry.Name)
                $item.Name = $entry.Name
                $item.Tag = [bool]$cam.enabled
                $displayName = if ($cam.display_name) { [string]$cam.display_name } elseif ($cameraEntries.Count -eq 1) { 'Camora Virtual Camera' } else { "Camora Virtual Camera $($i + 1)" }
                $format = "$($cam.video.width) x $($cam.video.height) @ $($cam.video.fps) fps"
                $key = 'camera/' + $entry.Name
                $worker = $status.workers.$key
                $camState = if ($worker) { $worker.state } elseif ($cam.enabled) { 'starting' } else { 'paused' }
                foreach ($field in @($displayName, $cam.device, $cam.source, $format, $camState)) { $null = $item.SubItems.Add([string]$field) }
                $null = $cameras.Items.Add($item)
                if ($selectedCamera -ceq $item.Name) { $item.Selected = $true }
            }
        } finally { $cameras.EndUpdate() }
        Update-Selection
    }
}

$timer = New-Object Windows.Forms.Timer
$timer.Interval = 650
$timer.Add_Tick({
    try {
        if ($script:pendingChange -and $script:pendingChange.IsCompleted) {
            $request = $script:pendingChange
            $script:pendingChange = $null
            $result = $request.GetAwaiter().GetResult()
            try { $null = $result.EnsureSuccessStatusCode() } finally { $result.Dispose() }
            Update-Selection
        }
        if (-not $script:pendingStatus) {
            $script:pendingStatus = $api.GetStringAsync('status')
            $script:pendingConfig = $api.GetStringAsync('config')
        } elseif ($script:pendingStatus.IsCompleted -and $script:pendingConfig.IsCompleted) {
            $statusRequest = $script:pendingStatus
            $configRequest = $script:pendingConfig
            $script:pendingStatus = $null
            $script:pendingConfig = $null
            $status = $statusRequest.GetAwaiter().GetResult() | ConvertFrom-Json
            $config = $configRequest.GetAwaiter().GetResult() | ConvertFrom-Json
            Render-Status $status $config
        }
    } catch {
        $summary.Text = $_.Exception.GetBaseException().Message
        $routes.Items.Clear()
        $cameras.Items.Clear()
        $services.Items.Clear()
        $script:serviceSignature = $null
        Update-Selection
    }
})
try {
    $timer.Start()
    [Windows.Forms.Application]::Run($window)
} finally {
    $timer.Dispose()
    $window.Dispose()
    $api.Dispose()
}
