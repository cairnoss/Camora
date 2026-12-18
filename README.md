# Camora

<img src="assets/branding/camora.svg" alt="Camora logo" width="56" height="56">

**Any Camera. Any Protocol. Any Destination.**

Camora is a self-hosted video router. Connect cameras, screens, media files, and network streams to live outputs, local recordings, or virtual cameras. Manage your local engine in the native Windows app, use the web dashboard for remote access, or automate routes with the CLI.

![Native Camora Desktop overview showing a test-pattern snapshot, a running route, and recent activity](docs/screenshots/desktop-overview.png)

## What you can do

| Task | Camora features |
| --- | --- |
| Capture video | Cameras, screens, files, test patterns, and RTSP, RTMP, HTTP(S), UDP, or SRT feeds |
| Send and record | HLS, RTSP, RTMP, UDP or SRT MPEG-TS, and local MPEG-TS recordings |
| Publish a virtual camera | Windows 11 with the Camora provider installed, or Linux with a provisioned v4l2loopback device |
| Manage routes | Choose the source, output, resolution, and frame rate. Pause or resume routes independently. |
| Operate the engine | Native WinUI desktop on Windows, remote browser dashboard, CLI, TUI, and HTTP API |

## Get started on Windows

1. Run `Camora-Windows-x64.msi` and open **Camora Desktop** from Start. The x64 package bundles FFmpeg and MediaMTX. See the [developer guide](DEVELOPER.md#build-the-windows-msi) to build the installer from source.
2. In **Overview**, choose **Use a test pattern**, then **Snapshot**. This lets you check the preview without a camera.
3. In **Outputs**, add a destination. In **Routes**, connect your source to that output.

Closing the window keeps routes running and hides Camora in the system tray. Click the tray icon to restore the window. Right-click it and select **Exit Camora and stop engine** to shut down the engine and its managed services.

![Native Add route dialog with source, output, resolution, frame rate, and enable controls](docs/screenshots/desktop-route-editor.png)

## Run from the terminal

The MSI adds `camora` to PATH. Open a new terminal to use it.

```powershell
camora daemon start
camora status
camora daemon stop
```

Use `camora desktop` to open the Windows app or `camora tui` to manage routes in a terminal. For remote browser access, open the daemon’s dashboard URL. The control listener defaults to `127.0.0.1:8765`. See [remote access configuration](DEVELOPER.md#configuration) and [security guidance](SECURITY.md) before exposing it to other hosts.

## Uninstall on Windows

Exit Camora from the tray, then open **Settings → Apps → Installed apps → Camora Desktop → Uninstall**. The current MSI removes its files, Start menu shortcut, PATH entry, and the current user’s default settings, log, and media cache for that bundle. Recordings, custom profiles, older runtime caches, and separately installed virtual-camera providers are preserved.

## Documentation

- [Developer commands, testing, MSI builds, and deployment](DEVELOPER.md)
- [HTTP API](docs/api.md)
- [Contributing](CONTRIBUTING.md)
- [Version and platform details](version.md)
