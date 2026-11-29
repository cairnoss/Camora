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

When changing a media backend, report which operating system, FFmpeg build, and physical or virtual devices were used for testing.
