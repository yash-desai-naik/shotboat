# Shotboat — feature checklist

A tray app written in Rust (Win32 + egui). Build it with `cargo build --release`; the binary is `target\release\shotboat.exe`.
Run it once and it stays in the tray. Left- or right-click the tray icon for the menu; double-click opens the editor.
To quit, use the tray menu or `shotboat.exe --quit`.

Status key:
- ✅ verified on this PC (unit tests, CLI, or driving the real windows with posted messages)
- 🟡 built and compiles but never exercised (needs a hand test)
- ❌ not built

## Capture (global hotkeys, all can be changed in Settings)

| Feature | Default key | Status |
|---|---|---|
| Area capture on a frozen screen: drag, the editor opens with that exact size | Ctrl+Shift+2 | ✅ 5 rounds in a row, debug and release |
| Enter in the overlay captures the whole monitor | — | ✅ |
| Space switches to window mode, then click a window | Ctrl+Shift+3 opens straight into window mode | ✅ (PrintWindow, so covered windows come out whole) |
| Fullscreen (the monitor under the cursor) | Ctrl+Shift+1 | ✅ |
| Repeat last area | Ctrl+Shift+6 | ✅ |
| Active window capture | Ctrl+Shift+4 | 🟡 |
| Scrolling capture: auto-scroll or scroll by hand, Enter/Done finishes, Esc cancels, sticky footers handled, reverse direction, max height | Ctrl+Shift+5 | ✅ flow runs end to end and the stitcher passes unit tests · 🟡 stitching against a real long page |
| OCR: select an area and its text is copied (QR codes too) | Ctrl+Shift+7 | ✅ Windows OCR engine via CLI · 🟡 hotkey flow |
| Delayed fullscreen capture (3/5/10 s from tray, default from Settings) | Ctrl+Shift+8 | 🟡 |
| Open the clipboard image in the editor | Ctrl+Shift+9 | ✅ |
| Open a file via `shotboat.exe image.png` / Open with | — | ✅ · Ctrl+O and drag-drop onto the window 🟡 |
| Multi-monitor with negative coordinates | — | ✅ (2 screens, 3840×1080 virtual) · mixed DPI 🟡 (only same-DPI screens here) |
| Hotkeys are registered globally | — | ✅ · the "hotkey already taken" toast 🟡 |
| Single instance; a second launch opens the editor in the running copy; `--quit` | — | ✅ |

### Overlay during area selection
- **Built:**
  - Frozen, dimmed screen with a small pointer cross (no screen-wide guide lines).
  - Magnifier lens with pixel grid, hex colour and coordinates; off by default, **L** toggles it (remembered), holding **Z** shows it zoomed.
  - Hold **Z** for a 10× lens; hold **Ctrl** to slow the cursor.
  - **Arrows/WASD** move the cursor 1 px (Shift: 10 px).
  - **Shift** makes the selection square; a W×H readout shows the size.
  - Hovered windows are outlined.
  - **Tab** copies the colour; **Shift+Tab** copies the darkest pixel nearby.
  - **Esc** or right-click cancels.
- **Verified ✅:** rendering, drag, Enter, Space+click, Esc.
- **Not exercised 🟡:** L, Z, Ctrl slow-down, nudging, Tab.

## After capture
- **✅ Editor placement:** the editor opens on the monitor you captured on, sized to the image, at 100% when the image fits and fit-to-window otherwise.
- **✅ Hide and reopen:** closing the window hides it to the tray, and the next capture reopens it.
- **✅ Clipboard:** it holds both DIB and PNG (round-trip tested).
- **🟡 Not exercised:** auto-copy / auto-save and the toasts.

## Library: context-aware screenshot organization

| Feature | Status |
|---|---|
| Every capture (area, window, fullscreen, scrolling, repeat) is filed at `<save folder>\<App>\<context> <date>.png`; OCR-only captures, clipboard images and opened files are not filed | ✅ area and fullscreen captures checked · 🟡 window, active window, scrolling, repeat (same code path, not run) |
| App detection: the window under the selection, the picked window, or for fullscreen the foreground window on that monitor; installed web apps (PWAs) get their own name | ✅ Chrome-hosted Teams → "Microsoft Teams", Windows Terminal |
| File names from the window title without the app name; hostile titles (`<>:"/\|?*`, CON/NUL, `..`, very long) are made safe, and paths stay under 240 characters | ✅ unit tests |
| Full-screen captures are named after their OCR headline (wrapped headings joined, side-by-side text kept apart) | ✅ on 4 real screens + unit tests |
| Background OCR of every capture; the index lives in `%LOCALAPPDATA%\Shotboat\library` (JSON lines + thumbnails); bad or truncated lines are tolerated | ✅ |
| Search by app, title, date and on-screen text, with `app:` filter and matching snippet; `--search` on the command line | ✅ found a capture by a name only present in its OCR text |
| Library view (Ctrl+L, tray → Library…, optional hotkey): app sidebar with counts, thumbnail grid, search box | ✅ renders · 🟡 clicking a card, its right-click menu (open, copy image, copy text, pin, show in folder, move to Recycle Bin) |
| Settings carried over from WinShotter (the working name), old Run entry removed | 🟡 (nothing to migrate on this PC) |
| Saving over a library file then re-indexing: one file, one entry, the new text searchable and the old text gone | ✅ `--library-selftest` · 🟡 pressing Ctrl+S itself (it calls the same functions, after waiting for the capture to be filed) |
| Move to Recycle Bin from the library (file goes to the bin, entry disappears) | ✅ `--library-selftest` · 🟡 the menu item |
| Settings: library on/off, OCR on/off, folder template (`{app}`, `{YYYY}`, `{MM}`, `{DD}`, `/` for levels); file names can use `{context}`, `{app}`, `{title}` | 🟡 |

**Default:** the library is **on**, so every capture is saved to `Pictures\Shotboat\<App>\` and OCR'd. Turn it off in Settings to get the old "only save when I press Ctrl+S" behaviour.

## Editor

Every tool renders correctly: unit tests plus a visual check with `--render-demo`. **Using the tools with mouse and keyboard in the editor has not been exercised 🟡.** That needs a person; it is the main thing to try first.

| Tool | Key | Notes |
|---|---|---|
| Select / crop | V | drag to select, Enter crops, Ctrl+click selects a flat-coloured object, A fits the selection to content, `[` `]` shrink/grow, arrows move, Ctrl+arrows resize, Q/W zoom to the corners, C copies the average colour, B blurs, Del erases |
| Arrow | A | tapered, uniform or double-headed; Shift snaps to 45° |
| Line | L | |
| Rectangle / Oval | R / O | outline or filled; Shift makes a square or circle |
| Text | T | plain, outlined or label; click it again to edit |
| Highlighter | H | multiply blend, like a real marker |
| Pen | P | smoothed freehand |
| Step counter | N | auto-increments; a single digit 0–9 sets the next number |
| Blur / Pixelate | B / X | adjustable strength |
| Smart erase | E | fills from the surrounding pixels |
| Spotlight | S | 1–9 set the shade |
| Magnifier callout | M | drag the callout to move it |
| Ruler | U, or arrows with nothing selected | measures the gap between edges, mouse wheel sets sensitivity, click stamps the measurement |

**Also built (all 🟡):**
- **Editing objects:** move, resize handles, Alt+drag to duplicate, Ctrl+D, Delete, undo/redo.
- **Zoom and pan:** the wheel zooms at the cursor; Ctrl+1 fits, Ctrl+0 is 100%, Ctrl+2 zooms to the selection, Z+click zooms in at a point. Pan with right/middle drag or Space+drag.
- **Colour:** Tab copies the colour under the cursor. The status bar shows the colour; click it to switch format (HEX, hex, RGB, HSL, OKLCH, 0x). The WCAG contrast ratio of the selection is shown too.
- **Copy:** Ctrl+C copies only the selection if there is one, otherwise the whole image.
- **Save:** Ctrl+S saves to your folder using the filename template; an opened file is overwritten. Save As is Ctrl+Shift+S.
- **Pin, OCR and QR:** Pin is Ctrl+P, OCR is Ctrl+E, and QR decoding has a toolbar button.
- **Backdrop:** K turns it on, with 10 gradients, padding, rounded corners and shadow.
- **Rotate:** Ctrl+R. It flattens annotations into the image.
- **Paste:** Ctrl+V pastes an image as a layer.
- **History:** Ctrl+[ / Ctrl+] step through previous screenshots. The last 20 are kept in memory.
- **Esc:** copies and closes (configurable). F1 opens a cheat sheet. Settings has its own window.
- **Tab, Enter and Space:** kept away from egui's focus handling, so they can't press toolbar buttons.

**Drag-out (🟡, risky):** the "Drag ⇲" button starts a Windows drag-and-drop of the image inside the UI frame. It could not be tested here and may freeze or crash the editor. If it misbehaves, use Copy or Save instead.

## Pins
Built (🟡, nothing here exercised):
- Borderless, always on top, with a drop shadow.
- Drag to move; the wheel resizes around the cursor.
- Ctrl+wheel or 1–9/0 sets opacity.
- Ctrl+C copies, Ctrl+S saves, E opens the pin in the editor.
- Right-click menu; double-click or Esc closes.

## Settings (JSON at `%APPDATA%\Shotboat\settings.json`)
Built (🟡):
- Save folder and filename template.
- PNG/JPEG/Auto and JPEG quality.
- What happens after capture, and what Esc does.
- Default zoom, always on top, colour format, toasts.
- Scrolling options, keeping line breaks in OCR, the delay.
- All hotkeys.
- Start at sign-in (HKCU Run key): Settings, the tray's **Start with Windows** item, or the installer's checkbox (silent updates don't touch it). The registry is the truth; Settings follows it at startup.

**Heads-up:** the default hotkeys, Ctrl+Shift+1…9, override those combinations in every app (Docs, Slack and Excel use some of them). Change them in Settings if they get in your way.

## Updates

- ✅ Daily check against GitHub Releases (WinHTTP, generic user agent, no data sent); off in Settings.
  `--check-update` checks from a terminal.
- ✅ Notification and tray item offer a newer version; Settings shows it with **Update now**.
- 🟡 Installed copy: download, SHA-256 check against `SHA256SUMS.txt`, hand-over to a copy of the
  exe (`--apply-update`) that waits for Shotboat to quit, runs the installer silently into the same
  folder and restarts it. Tested up to the installer step (against the real 0.1.4 release, with a
  test copy pretending to be 0.1.3); the silent install itself is tested by the release workflow.
  The first real end-to-end run is 0.1.5 → the next release.
- ✅ Portable or self-built copy: opens the release page.

## Not built ❌
- **Drawing and editing:**
  - hand-drawn styles, curved arrows, Ctrl+R randomize
  - Space to move a shape while drawing it
  - object snapping
  - two-digit step-counter entry
  - Tab-picks-colour while editing text
  - image resize
  - expanding the canvas when you draw outside the image
- **Selection and measuring:**
  - Alt-preview and click-an-edge auto-adjust
  - Shottr's "outer size" ruler (Shift)
  - the Alt+S / Alt+D guides
  - APCA contrast (WCAG only)
  - Z+drag zoom-to-area (Z+click works)
- **Capture and output:**
  - "Add capture" (append to the canvas)
  - the before/after GIF
  - the thumbnail-instead-of-editor mode
  - window-capture shadow and wallpaper modes (Backdrop covers it)
  - text-only blur mode
- **App:**
  - cloud and S3 upload, printing
  - URL-scheme automation (there are CLI flags instead)
  - automatic clean-up of old library captures (delete them from the Library or in Explorer)
  - hiding the tray icon
  - toast style options

## Diagnostics / CLI
- **Flags:**
  - `--capture-full out.png`, `--capture-window out.png`
  - `--ocr img`, `--qr img`
  - `--clipboard-roundtrip`, `--list-windows`
  - `--render-demo in.png out.png`
  - `--quit`, `--search "words app:name"`, `--headline img`, `--export-icon out.ico`
  - `--library-selftest` (files, edits, re-indexes and deletes a test capture in your current library)
- **Log:** written to `%TEMP%\Shotboat\shotboat.log`.
