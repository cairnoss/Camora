# Contributing to Camora

Install stable Rust and FFmpeg, then run the checks from the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
node --check apps/web/camora.js
```

On Windows, the smoke script exercises the actual CLI, daemon, FFmpeg, and HTTP API:

```powershell
cargo build --workspace --locked
powershell -NoProfile -File tests/smoke.ps1
```

To verify the single-executable Windows package, run `powershell -NoProfile -File tests/bundle.ps1` after packaging. The test removes FFmpeg and MediaMTX from the Camora process PATH and verifies the bundled RTSP stream and service shutdown.

To exercise the Windows Media Foundation provider without an Administrator install, build the workspace and compile `tests/windows-camera-reader.cpp` in an x64 Visual Studio Developer Command Prompt.

```bat
cl /EHsc /std:c++20 /MT tests\windows-camera-reader.cpp /link mfplat.lib mfreadwrite.lib mfuuid.lib ole32.lib
windows-camera-reader.exe PATH_TO_CAMORA_VIRTUAL_CAMERA_DLL
```

Pass the absolute path to `CamoraVirtualCamera.dll` in the virtual-camera crate’s Cargo build output. The probe opens the COM source in-process and checks an NV12 frame delivered through an isolated named pipe. Use it with slot 4 free.

When changing a media backend, report which operating system, FFmpeg build, and physical or virtual devices were used for testing.
