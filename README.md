# Camora

<img src="assets/branding/camora.svg" alt="Camora logo" width="64" height="64">

**Any Camera. Any Protocol. Any Destination.**

Camora is a self-hosted video router. It connects cameras, screens, media files, and network streams to live outputs, recordings, or virtual cameras on Windows and Linux. A background daemon runs the routes, and the web dashboard, Windows desktop app, CLI, and terminal UI use the same configuration.

> **Version 0.1.0** · Source builds and Windows x64 packaging are documented. macOS virtual camera output is pending. [Version and project details](version.md)

## Quick start on Windows

Use the packaged Windows x64 `camora.exe` from `dist`. The package bundles FFmpeg and MediaMTX, which Camora starts and stops as needed. See [Build from source](#build-from-source) if you are starting from a checkout.

Run these commands from the project directory in PowerShell.

| Action | Command |
| --- | --- |
| Start Camora and open the desktop app | `.\dist\camora.exe desktop` |
| Start the background daemon | `.\dist\camora.exe daemon start` |
| Check routes and services | `.\dist\camora.exe status` |
| Stop the daemon and its managed services | `.\dist\camora.exe daemon stop` |

Open the [web dashboard](http://127.0.0.1:8765/) to configure sources, outputs, and routes. Choose **Use a test pattern** on Overview to verify video capture without a physical camera. The **Services** tab shows the daemon, media engine, local RTSP listeners, virtual-camera support, and connected capture agents.

### Try a local RTSP stream

Run this with the Windows package to create a route from a generated test pattern.

```powershell
.\dist\camora.exe source add test-pattern --type test
.\dist\camora.exe output create local-preview --type rtsp --destination rtsp://127.0.0.1:8554/preview
.\dist\camora.exe route create preview --source test-pattern --output local-preview --resolution 640x360 --fps 30
```

Open `rtsp://127.0.0.1:8554/preview` in an RTSP player on the same computer. The packaged daemon starts the local listener when the route is enabled. The [Routes page](http://127.0.0.1:8765/#routes) shows the playback address and has a **Copy** button. If a remote streaming server supplies a separate viewer address, set **Playback URL** when editing the output.

For RTSP playback on your local network, set the output destination to the Camora host’s LAN address, for example `rtsp://192.168.0.83:8554/preview`. Camora starts its RTSP listener on that interface. Open the same URL in an RTSP player on another device and allow the stream’s TCP port through the host firewall for your private network.

You can also publish a built-in HTTP HLS stream (`--type hls`), using `127.0.0.1` for local playback or `0.0.0.0` to serve containers and LAN clients:

```powershell
.\dist\camora.exe output create web-hls --type hls --destination http://0.0.0.0:8888/live/index.m3u8
```

## Media and platform support

| Category | Supported options |
| --- | --- |
| Inputs | Test pattern, media file, RTSP, RTMP, HTTP(S), UDP, and SRT |
| Device capture | DirectShow cameras and desktop on Windows, V4L2 cameras and X11 on Linux, and AVFoundation on macOS |
| Outputs | HLS (HTTP), RTSP, RTMP, UDP and SRT MPEG-TS, local MPEG-TS recording, and a discard output for testing |
| Virtual cameras | Windows 11 with the Camora provider installed, or Linux with a provisioned [v4l2loopback](https://github.com/v4l2loopback/v4l2loopback) device. macOS virtual-camera output is pending. |
| Controls | Web dashboard, Windows desktop app, CLI, TUI, and [HTTP API](docs/api.md) |

Media file sources loop by default. Clear **Loop video** or add the source with `--no-loop` to play once. Use absolute paths on the daemon host for files and recordings. Recordings require a fresh `.ts` destination for each session. Use `camora discover` to list capture devices and `camora tui` to manage routes from a terminal.

### Windows virtual cameras

The Windows x64 executable includes the Media Foundation camera provider. On Windows 11, install it once from an **Administrator PowerShell** in the project directory.

```powershell
.\dist\camora.exe camera install
```

Windows loads the provider from Program Files. Run the daemon normally after setup, then use **Virtual cameras → Add camera** in the web dashboard. Choose a source, a camera slot, and an optional display name. Camora publishes the camera for the current Windows user while its route is active.

Windows supports four virtual camera slots (`windows-1` through `windows-4`) with configurable resolution and frame rate (defaulting to 1280 × 720 at 30 fps). You can also create, pause, or resume a camera from the CLI.

```powershell
.\dist\camora.exe source add test-pattern --type test
.\dist\camora.exe camera create preview-camera --source test-pattern --device windows-1 --resolution 1280x720 --fps 30
.\dist\camora.exe camera disable preview-camera
.\dist\camora.exe camera enable preview-camera
```

### Linux virtual cameras

For a Linux virtual camera, provision a writable loopback device, then connect a configured source to it.

```sh
camora camera create office-camera --source test-pattern --device /dev/video10
camora camera list
```

## Build from source

Install stable Rust and an FFmpeg build with libx264 and the protocols and devices you plan to use. Windows source builds also need the MSVC C++ build tools and a Windows 11 SDK to build the bundled camera provider. Put FFmpeg on the daemon host’s PATH. The source build can also use `CAMORA_FFMPEG_PATH` and `CAMORA_MEDIAMTX_PATH` to select specific executables.

```sh
cargo build --release --locked
```

The executable is `target/release/camora` on Linux and macOS and `target/release/camora.exe` on Windows. Run `camora daemon run` to keep the daemon in the foreground, or `camora daemon start` to run it in the background.

To assemble the Windows package, supply standalone Windows x64 builds of FFmpeg and MediaMTX and a text file containing the notices for those builds. From PowerShell, run:

```powershell
.\target\release\camora.exe bundle --ffmpeg C:\tools\ffmpeg.exe --mediamtx C:\tools\mediamtx.exe --notices C:\tools\runtime-notices.txt --output dist/camora.exe
```

The [packaging script](platform/windows/package-camora.ps1) provides the same workflow. Run `.\dist\camora.exe notices` to read the embedded component notices. Keep generated packages out of Git. If you distribute a package through GitHub Releases, include the notices and corresponding source materials required by the bundled builds. [GitHub release guidance](https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github#distributing-large-binaries) · [FFmpeg licensing](https://ffmpeg.org/legal.html) · [MediaMTX license](https://github.com/bluenviron/mediamtx/blob/main/LICENSE)

## Configuration

Camora stores settings in TOML. See [the example configuration](configs/camora.toml). Use `camora config export backups/backup.toml` to save a copy or `camora config import backups/backup.toml` to replace the active configuration. A `.json` extension selects JSON.

| Setting | Purpose |
| --- | --- |
| `CAMORA_CONFIG` | Path to the daemon configuration file |
| `CAMORA_DATA_DIR` | Directory for `camora.toml` when no explicit path is set |
| `CAMORA_HOST` and `CAMORA_PORT` | Control listener address and port. Defaults are `127.0.0.1` and `8765`. |
| `CAMORA_API_TOKEN` | Bearer token. Required for a non-loopback listener. |
| `CAMORA_SERVER_URL` | Remote daemon URL for CLI and TUI commands. Can also be set with `--server`. |

Default user settings live in `%LOCALAPPDATA%\Camora` on Windows, the XDG configuration directory on Linux, and `~/Library/Application Support/Camora/` on macOS. Keep local profiles, configuration exports, recordings, and credentials outside the source tree or in ignored directories such as `.local/`, `backups/`, and `recordings/`. See [SECURITY.md](SECURITY.md) for remote access and credential handling.

## Remote capture

On the daemon, add an SRT listener source and connect it to an output so a receiver starts.

```sh
camora source add uplink --type srt --url 'srt://0.0.0.0:9000?mode=listener'
camora output create check --type null
camora route create remote-check --source uplink --output check
```

Set `CAMORA_API_TOKEN` on both hosts. Then run the capture agent on the device host with your daemon’s control URL and media address.

```sh
camora --server https://camora.example agent capture --id studio --type test --destination 'srt://192.168.1.20:9000?mode=caller'
camora --server https://camora.example agent list
```

The control connection and SRT media link use separate addresses. Use a private media network or configure an SRT passphrase on both endpoints.

## Deployment and development

- [Dockerfile](docker/Dockerfile) for a headless container. Build with `docker build -f docker/Dockerfile -t camora/server .`. Supply `CAMORA_API_TOKEN` when running the container. Mount persistent data at `/var/lib/camora` and bind the published control port to the intended interface.
- [systemd unit](platform/linux/camorad.service) for Linux hosts. It uses `/etc/camora/camora.env` for environment settings and `/var/lib/camora` for daemon data.
- [Web dashboard source](apps/web) and [Windows desktop client](apps/desktop).
- [Contributing](CONTRIBUTING.md) for formatting, linting, builds, and smoke tests.
