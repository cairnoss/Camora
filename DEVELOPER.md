# Developing Camora

Run these commands from the repository root. Windows examples use PowerShell.

## Prerequisites

- Stable Rust with Cargo, rustfmt, and Clippy.
- Windows desktop builds need the .NET 10 SDK. Windows engine builds need the MSVC C++ build tools and Windows 11 SDK for the virtual-camera provider.
- Media tests need FFmpeg with libx264 and ffprobe. RTSP tests need MediaMTX. Set `CAMORA_FFMPEG_PATH` and `CAMORA_MEDIAMTX_PATH` to select explicit executables.

## Run locally

```powershell
cargo dev
```

This starts the Windows engine and WinUI desktop, then watches for changes. Editing C# or XAML rebuilds Desktop. Editing the engine or embedded web dashboard rebuilds the engine. Press Ctrl+C or enter `q` to end the session. The development config is in `.build/dev/camora.toml`. The default development dashboard is at `http://127.0.0.1:18765/`. Set `CAMORA_DEV_PORT` to change that port.

For engine debugging, run the daemon in the foreground. Use a second terminal for other CLI commands.

```powershell
$env:RUST_BACKTRACE = '1'
cargo run -p camora -- daemon run
```

```powershell
cargo run -p camora -- status
cargo run -p camora -- doctor
cargo run -p camora -- daemon stop
```

## Run checks

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --manifest-path tools/dev/Cargo.toml --locked
dotnet build apps/Camora/Camora.csproj -c Release
node --check apps/web/camora.js
```

Run the package smoke tests against the Windows build after packaging. The optional `-TestControls` switch requires Microsoft WinApp CLI and an interactive Windows desktop.

```powershell
pwsh -NoProfile -File .\tests\smoke.ps1 -BuildDirectory .\dist\windows-x64
pwsh -NoProfile -File .\tests\desktop.ps1 -BuildDirectory .\dist\windows-x64
pwsh -NoProfile -File .\tests\desktop.ps1 -BuildDirectory .\dist\windows-x64 -TestControls
pwsh -NoProfile -File .\tests\bundle.ps1 -Binary .\dist\windows-x64\camora.exe
```

## Build the Windows MSI

Install WiX once with the .NET SDK:

```powershell
dotnet tool install wix --version 5.0.2 --tool-path .build/wix --allow-roll-forward
```

Place standalone x64 builds of FFmpeg and MediaMTX plus their runtime notices under `.build/release-inputs`, or supply your own input paths. This directory is local and is not populated by a fresh checkout.

```powershell
cargo build --release --locked -p camora
dotnet build apps/Camora/Camora.csproj -c Release -o target/winui-release

.\platform\windows\package-camora.ps1 -Ffmpeg .build\release-inputs\ffmpeg.exe -MediaMtx .build\release-inputs\mediamtx.exe -RuntimeNotices .build\release-inputs\notices.txt -Output dist\windows-x64\camora.exe
```

The package is written to `dist/windows-x64/Camora-Windows-x64.msi`. Add `-IncludeZip` to produce a portable archive. Keep generated packages out of Git. Run `dist/windows-x64/camora.exe notices` to check bundled runtime notices before distributing the package.

## Try an RTSP route

```powershell
camora source add test-pattern --type test
camora output create local-preview --type rtsp --destination rtsp://127.0.0.1:8554/preview
camora route create preview --source test-pattern --output local-preview --resolution 640x360 --fps 30
```

With the engine running, open `rtsp://127.0.0.1:8554/preview` in an RTSP player.

On Windows 11, install the virtual-camera provider once with `camora camera install` from an administrator PowerShell. Linux virtual cameras require a provisioned v4l2loopback device.

## Configuration

Camora stores settings in TOML. See [the example configuration](configs/camora.toml). Use `camora config export backups/backup.toml` to save a copy or `camora config import backups/backup.toml` to replace the active configuration. A `.json` extension selects JSON.

| Setting | Purpose |
| --- | --- |
| `CAMORA_CONFIG` | Path to the daemon configuration file |
| `CAMORA_DATA_DIR` | Directory for `camora.toml` when no explicit path is set |
| `CAMORA_HOST` and `CAMORA_PORT` | Control listener address and port. Defaults are `127.0.0.1` and `8765`. |
| `CAMORA_API_TOKEN` | Bearer token. Required for a non-loopback listener. |
| `CAMORA_SERVER_URL` | Remote daemon URL for CLI and TUI commands. Can also be set with `--server`. |

Default user settings live in `%APPDATA%\Camora\config` on Windows, the XDG configuration directory on Linux, and `~/Library/Application Support/Camora/` on macOS. Keep local profiles, configuration exports, recordings, and credentials outside the source tree or in ignored directories such as `.local/`, `backups/`, and `recordings/`. See [SECURITY.md](SECURITY.md) for remote access and credential handling.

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
- [Web dashboard source](apps/web) and [Windows desktop client](apps/Camora).
- [Contributing](CONTRIBUTING.md) for formatting, linting, builds, and smoke tests.

