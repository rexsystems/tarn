# Tarn on GPUI (desktop)

The desktop app can run without a webview. `tarn-gpui` draws the same UI
with [GPUI](https://www.gpui.rs) and talks to the same Rust backend as the
Tauri app. Android and iOS keep using the Tauri app.

## Build and run

```sh
pnpm install
pnpm run build          # the Tauri context still embeds dist/ (sign-in helper)
cd src-tauri
cargo run --release --features native --bin tarn-gpui
```

Settings, the cache, downloads and the sign-in session are shared with the
Tauri app, so both read the same data.

## What is different inside

- **Google sign-in** opens a small helper window (`tarn-gpui --login-helper`)
  that uses the system webview only for Google's own page. The session goes
  back to the main app and the helper closes.
- **Window chrome**: Windows uses native caption buttons and snapping, macOS
  keeps the traffic lights over the custom title bar, Linux draws its own
  resize edges.
- **Music video background** is decoded in-process (OpenH264).

## Status by platform

- Linux: built and compared screen by screen with the webview version.
- Windows: compile-checked (`--target x86_64-pc-windows-gnu`), not run.
- macOS: not compiled yet (needs the Apple SDK); please try a build on a Mac.
