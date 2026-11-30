# Developing Shotboat

## Build and test

```
cargo build            # debug, with a console for CLI output
cargo build --release  # target\release\shotboat.exe, no console window
cargo test             # unit tests (rendering, measuring, stitching, naming, search, …)
```

You need Rust with the MSVC toolchain and the Windows SDK (`rc.exe` embeds the icon). If
`assets/icon.ico` is missing, `build.rs` skips the icon. To regenerate it after editing
`assets/icon.svg`, run `shotboat --export-icon assets\icon.ico`.

## Layout

| File | What it does |
|---|---|
| `src/main.rs` | entry point, CLI flags, app messages, single instance |
| `src/shell.rs` | the resident Win32 thread: tray, global hotkeys, capture dispatch, toasts, pins |
| `src/overlay.rs` | frozen-screen area/window selector (GDI) |
| `src/scroll.rs` | scrolling capture: frame, auto-scroll, panel |
| `src/stitch.rs` | matches scrolled frames by row hashes and appends new rows |
| `src/editor.rs` | the egui editor window: tools, view, keyboard, settings |
| `src/editor/library_ui.rs` | the Library view |
| `src/render.rs` | annotation model and rasteriser (tiny-skia + ab_glyph): the single source of truth for exports |
| `src/measure.rs` | ruler edges, smart select, auto-trim, colours, contrast |
| `src/context.rs` | which app a capture came from, title cleaning, OCR headline, safe names |
| `src/library.rs` | filing, the background OCR worker, the JSON-lines index, search |
| `src/winutil.rs` | capture, clipboard, OCR, dialogs, files, icon |
| `src/settings.rs` | settings (JSON in `%APPDATA%\Shotboat`), hotkey parsing, file name templates |

## Threads

- **The egui thread (main) owns the editor window.**
  - eframe always shows the root window after its first frame, so the editor starts off-screen
    and hides itself again for the first few frames.
  - The editor is shown and positioned from the shell thread with Win32 calls, followed by an
    `AppMsg`.
- **The shell thread runs a plain Win32 message loop.**
  - It owns the tray icon, the hotkeys, the capture overlay, toasts and pins.
  - The overlay and scrolling capture run nested message loops on this thread.
- **The library thread** files captures and runs OCR, one job at a time. A capture's path is
  fixed when it is first written. OCR only updates the index (newer lines for the same id win).
  Ctrl+S on a fresh capture waits for its path, then saves over it.
- **Messages:** the threads talk through channels. `AppMsg` goes to the editor and wakes it with
  `request_repaint`. `shell::Cmd` goes to the shell, followed by a `PostMessage`.

## Testing without clicking

Some checks can't use real input. Antivirus here deletes test scripts that inject input, and
synthetic clicks don't reach egui reliably. So the GUI is driven with posted window messages, run
inline in PowerShell rather than from a `.ps1` file:

| To check | Do this |
|---|---|
| A hotkey | post `WM_HOTKEY` to the `ShotboatShell` window. The id is the hotkey's position in `hotkey_modes` + 1: 1 area, 2 fullscreen, 3 window, 5 scrolling, 6 repeat, 11 library. |
| Area capture | post `WM_MOUSEMOVE` / `WM_LBUTTONDOWN` / `WM_LBUTTONUP` to `ShotboatOverlay`. Use client coordinates: screen minus the virtual-screen origin. |
| Overlay keys | post `WM_KEYDOWN` (Enter, Space, Esc) to the overlay |
| Finish scrolling | post `WM_HOTKEY` 901 (done) or 900 (cancel) to `ShotboatScrollPanel` |
| Hide the editor | post `WM_CLOSE` to the editor window. It hides; the app keeps running. |

**Reading the results:**
- The diagnostic log is `%TEMP%\Shotboat\shotboat.log`. It records sizes and ids, never titles or
  recognised text.
- `--capture-full` takes a screenshot of the result.
- `--search ""` lists the library.

**Other CLI checks:**
- `--render-demo in.png out.png`: every annotation type
- `--headline image.png`: OCR headline detection
- `--clipboard-roundtrip`
- `--capture-window`
- `--ocr`, `--qr`
- `--library-selftest`: files a test capture in the current library, OCRs it, saves an edited version over it, re-indexes, searches and deletes it. Point `save_folder` at a temp folder first.

## Releasing

1. Move the `[Unreleased]` notes in `CHANGELOG.md` under a new `## [x.y.z] - YYYY-MM-DD` heading
   and set the same `version` in `Cargo.toml` (then `cargo build` so `Cargo.lock` follows).
2. Commit, push, and push the tag `vx.y.z`.
3. `.github/workflows/release.yml` checks the tag against `Cargo.toml`, runs the tests, builds
   `shotboat.exe`, builds the installer from `installer/shotboat.iss` (Inno Setup 6, per-user,
   into `%LOCALAPPDATA%\Programs\Shotboat`), installs and uninstalls it once on the runner, and
   creates a **draft** release with the installer, the portable exe, `SHA256SUMS.txt`, and notes
   from the changelog section plus `.github/release-footer.md`.
4. Review the draft on GitHub and publish it.

The OCR models in `assets/models` are CC BY-SA 4.0 (see `THIRD-PARTY-NOTICES.md`); the installer
ships that notice next to the exe.
