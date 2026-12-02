# Changelog

All notable changes to Shotboat are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.6] - 2026-12-02

### Added

- **Start with Windows, easy to find.** The installer has a "Start Shotboat when I sign in to
  Windows" checkbox (on by default), and the tray menu has a **Start with Windows** item with a
  check mark. Settings shows the same switch. Updates leave your choice alone.

## [0.1.5] - 2026-11-30

### Added

- **Updates itself.** Once a day Shotboat asks GitHub whether a newer release exists; this is the
  only time it goes online, and nothing about you or your screenshots is sent. A newer version is
  offered in a notification and at the top of the tray menu. Click it and an installed Shotboat
  downloads the installer, checks it against the release's SHA-256 checksums, and restarts as the
  new version within seconds. A portable copy opens the download page instead.
  - Turn it off in Settings ("Check for updates once a day"), or check on demand from the tray
    (**Check for updates**), Settings (**Check now**) or a terminal (`shotboat --check-update`).
  - 0.1.4 can't update itself: install 0.1.5 by hand once, and updates come by themselves after that.

## [0.1.4] - 2026-11-30

First public release.

### Added

- **An installer** for Windows 10 and 11 (per-user, no administrator rights, Start menu entry,
  uninstall from Settings > Apps), and a portable exe, on
  [GitHub Releases](https://github.com/yash-desai-naik/shotboat/releases).
- **THIRD-PARTY-NOTICES.md:** the built-in text recognition models are CC BY-SA 4.0.

### Changed

- **A small, clean pointer cross** when selecting an area, instead of lines across the whole
  screen: four short white arms with a thin dark edge (visible on light and dark screens) and a
  gap in the middle so the pixel you're aiming at stays visible.
- **The magnifier and colour box are off by default** when you capture an area. Press `L` to turn
  them on (Shotboat remembers it), or hold `Z` for a quick zoomed look. `Tab` still copies the
  colour under the pointer either way.

## [0.1.3] - 2026-11-30

### Changed

- **Much better text recognition.** OCR now uses a built-in engine ([ocrs](https://github.com/robertknight/ocrs),
  models included, runs on your PC). Windows' own OCR missed small UI text: on a Claude Code
  usage panel it dropped "5h", "19%", "7%", "61%" and "24%", and read "Sun" as "sum". The
  built-in engine reads all of it. Windows OCR is still available in Settings for scripts other
  than Latin.
- **Recognised text comes out in reading order:** row by row, left to right, so a label and its
  value stay on one line ("5h 19% 15:20") instead of the columns being read separately.

## [0.1.2] - 2026-11-30

### Fixed

- **Scrolling capture no longer captures its own control panel.** When the selected area filled
  the screen's height, the "Auto-scrolling… / Manual / Cancel / Done" bar ended up inside it and
  broke the stitching. Shotboat's own windows (the panel, the red frame, toasts) are now invisible
  to screen grabs, and the panel goes beside the area when there's no room above or below.

## [0.1.1] - 2026-11-30

### Added

- **The tray tooltip shows the version and when it was built,** so you can tell which build is
  running (also `shotboat --version`).

- **The Library finds screenshots that aren't in its index** (copied into the save folder by hand,
  or after the index was lost). It looks when Shotboat starts and when the Library opens, and
  there's a **Rescan** button. The app comes from the folder name and the time from the file name.
  Screenshots you deleted stay deleted.

### Fixed

- **Scrolling capture of chats repeated the message box** after every scroll step and lost lines in
  between. Fixed bars at the top and bottom of the area (a chat's header and message box) are now
  recognised even while the text cursor blinks.
- **Scrolling up works.** Start at the newest messages of a chat and scroll up: the capture keeps
  where you started and builds the history above it in reading order. Auto-scroll turns around by
  itself when nothing moves. Scrolling back over what's already captured is ignored.
- **Scrolling capture copes with what's around the scrolling part:**
  - a playing video or animation in the page
  - a side panel that doesn't move
  - the blank insides of chat bubbles
  - mostly empty areas (the last measured step is reused when nothing contradicts it)

## [0.1.0] - 2026-11-30

First version, renamed from its working title WinShotter. Settings from WinShotter are carried
over once, and its old start-at-sign-in entry is removed the next time that setting is saved.

### Added

- **Capture:**
  - area capture on a frozen screen, with a magnifier lens, colour readout, a slow cursor (Ctrl),
    pixel nudging and window snapping
  - window, active-window and fullscreen capture
  - scrolling capture with stitching
  - repeat last area, delayed capture
  - OCR to the clipboard (QR codes too)
  - opening the clipboard image
  - every hotkey can be changed
- **Editor tools:** arrow, line, rectangle, oval, text, highlighter, pen, numbered steps, blur,
  pixelate, smart erase, spotlight, magnifier callout and ruler.
- **Editor features:**
  - select and crop, smart object selection, auto-fit
  - zoom and pan, undo and redo
  - copy, save, pin, drag out
  - OCR, QR, backdrop, rotate, history
- **Library: context-aware screenshot organization.**
  - **Filing:** every capture is filed under the app it came from and named by what it shows.
    Full-screen captures are named after their OCR headline.
  - **Search:** text is recognised in the background, and the Library (`Ctrl+L`) searches by app,
    title, date and on-screen text.
  - **Command line:** `--search` searches from a terminal.
- **Pins:** screenshots float on top; resize with the wheel, change opacity, copy or save them.
- **App:** settings, start at sign-in (opt-in), single instance, `--quit`, and opening an image
  given on the command line.
- **The Shotboat icon:** the family's boat, with a screenshot selection for a sail.
