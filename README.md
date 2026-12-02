<p align="center">
  <img src="assets/icon.svg" width="88" alt="Shotboat logo">
</p>

<h1 align="center">Shotboat</h1>

<p align="center">
  <b>Screenshots that remember what you captured, where you captured it, and why it might matter.</b><br>
  Capture · annotate · pin · OCR · a searchable library · Windows · local, nothing leaves your PC
</p>

Shotboat is a screenshot tool for Windows in the spirit of Shottr: a frozen-screen capture with a
pixel lens, an editor that's ready the moment you let go, and annotation tools built for pointing
things out. It joins its siblings [Fileboat](https://github.com/yash-desai-naik/fileboat), [Tableboat](https://github.com/yash-desai-naik/tableboat) and
[AgentBoat](https://github.com/yash-desai-naik/agentboat). It's written in Rust (Win32 and [egui](https://github.com/emilk/egui))
as one small executable, with no Electron, no WebView and no runtime. The only time it goes online
is an optional daily update check.

## Context-aware screenshot organization

Stop dumping every screenshot into one folder. **Screenshots should be organized by meaning, not
just by date.**

- **App-aware folders.** Every capture is filed under the app it came from:
  `Pictures\Shotboat\Google Chrome\…`, `…\Microsoft Teams\…`, `…\Visual Studio Code\…`. Installed
  web apps get their own folder, not the browser's.
- **Named by what it shows.** The file name is the window's title without the app name
  (`Q3 plan draft 2026-11-30 at 09.05.07.png`).
- **Full-screen intelligence.** A full-screen capture is read with OCR and named after its
  headline (the most prominent text on screen), not after whatever window happened to have focus.
- **Searchable history.** Every capture's text is recognised in the background. The **Library**
  (`Ctrl+L`, or **Library…** in the tray) finds screenshots from months ago by app, window title,
  date or *anything that was on screen*, and shows the matching words. `invoice app:chrome`
  narrows to one app.

**Redacting:** the library keeps the capture as taken. If you blur or erase something, press
`Ctrl+S` to save over the library copy. That also refreshes its thumbnail and searchable text.
Copying or pinning a redacted version leaves the original in the library.

Text recognition runs on your PC with a built-in engine ([ocrs](https://github.com/robertknight/ocrs))
that reads small screen text well. Windows' own OCR can be chosen in Settings for non-Latin scripts. The index lives in
`%LOCALAPPDATA%\Shotboat\library`. You can turn the library off, or keep it and turn off OCR, in
Settings.

## Capture

| | Default hotkey |
|---|---|
| Area, on a frozen screen (Space switches to window mode, Enter takes the whole screen) | `Ctrl+Shift+2` |
| Fullscreen (the monitor under the cursor) | `Ctrl+Shift+1` |
| Window: pick one; covered windows come out whole | `Ctrl+Shift+3` |
| Active window | `Ctrl+Shift+4` |
| Scrolling capture: scrolls for you and stitches, sticky footers handled | `Ctrl+Shift+5` |
| Repeat the last area | `Ctrl+Shift+6` |
| Copy text from the screen (OCR, QR codes too) | `Ctrl+Shift+7` |
| Delayed capture | `Ctrl+Shift+8` |
| Open the clipboard image | `Ctrl+Shift+9` |

All hotkeys can be changed in Settings. They are taken in every app, so change any that clash with
apps you use.

While you select an area:
- **Magnifier:** a lens with a pixel grid, the colour under the cursor and its coordinates. It's
  off by default; `L` turns it on or off (remembered), and holding `Z` shows it at 10×.
- **Precise pointing:** hold `Ctrl` to slow the cursor. Arrows or WASD move it by a pixel.
- **Sizing:** `Shift` makes the selection square, and a W×H readout shows its size.
- **Colour:** `Tab` copies the colour under the cursor.

## Edit

Each tool has a single-key shortcut:
- **Draw:** Arrow `A`, Line `L`, Rectangle `R`, Oval `O`, Text `T`, Highlighter `H`, Pen `P`, numbered Step `N`
- **Hide things:** Blur `B`, Pixelate `X`, Smart erase `E`
- **Draw attention:** Spotlight `S`, Magnifier callout `M`
- **Measure:** Ruler `U`, which measures the gaps between edges

**Selecting and cropping:** drag to select and press Enter to crop. Ctrl+click selects a flat
object. `A` fits the selection to its content, and `C` copies its average colour.

**Moving around:** zoom with the wheel, pan with the right mouse button, undo and redo.

**Output:** Copy (`Ctrl+C`), Save (`Ctrl+S`, which saves over the library copy), Pin (`Ctrl+P`,
the image floats on top of everything), OCR, QR, and Backdrop (`K`: gradient, padding, rounded
corners, shadow). `F1` lists every shortcut.

## Download

Get **`Shotboat_<version>_x64-setup.exe`** from the
[latest release](https://github.com/yash-desai-naik/shotboat/releases/latest) and run it. It
installs for your Windows user only (no administrator rights) into
`%LOCALAPPDATA%\Programs\Shotboat`, adds a Start menu entry, and starts Shotboat in the tray. A
newer installer upgrades in place and keeps your settings and library. There's also a portable
`Shotboat_<version>_x64-portable.exe` if you'd rather not install anything.

The builds aren't code-signed yet, so SmartScreen may say "Windows protected your PC": click
**More info**, then **Run anyway**. Each release lists SHA-256 checksums to check the download.

**Updates:** once a day Shotboat asks GitHub whether there's a newer release (nothing about you or
your screenshots is sent). If there is, a notification offers it: click it, and an installed copy
downloads the installer, checks its SHA-256, and restarts as the new version within seconds. A
portable copy opens the download page instead. Turn it off in **Settings** ("Check for updates once
a day"); the tray's **Check for updates** checks on demand.

**Start with Windows:** tick it in the installer, or use **Start with Windows** in the tray menu
(or Settings) any time.

Requires Windows 10 or 11, 64-bit. Uninstall from **Settings > Apps > Shotboat**; your screenshots,
settings and library index stay where they are.

## Status

Made and used daily on Windows 11. What's verified and what still needs hands-on testing is
tracked in [docs/FEATURES.md](docs/FEATURES.md); what changed in each version is in the
[changelog](CHANGELOG.md). How it's built, tested and released is in
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## Build from source

```
cargo build --release
target\release\shotboat.exe
```

Shotboat starts in the tray. `shotboat.exe --quit` stops it, `shotboat.exe image.png` opens an
image, and `shotboat.exe --search "words"` searches the library from a terminal.

## Credits

- Text recognition uses [ocrs](https://github.com/robertknight/ocrs) (MIT/Apache-2.0). Its models
  ship inside Shotboat and are licensed separately under **CC BY-SA 4.0**: Ocrs models
  (https://github.com/robertknight/ocrs-models), trained on the HierText dataset by Google
  Research. See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
- Inspired by [Shottr](https://shottr.cc) for macOS: its features and workflow, not its design.

## Contributing

Issues and pull requests are welcome. Please keep the project's budget in mind: one small
executable, low memory, no idle CPU, and nothing leaving the PC.

## License

[MIT](LICENSE) © 2026 Yash Desai, for Shotboat's code. The bundled OCR models are CC BY-SA 4.0
(see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)).

Shotboat is an independent project. It is not affiliated with or endorsed by Shottr, Microsoft or
any other company whose products it works with or mentions. Product names are trademarks of their
owners.
