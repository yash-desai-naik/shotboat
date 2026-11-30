---

## Download

| File | What it is |
|---|---|
| **Shotboat_{version}_x64-setup.exe** | Installer: Windows 10 and 11, 64-bit |
| **Shotboat_{version}_x64-portable.exe** | The same app as a single file, nothing installed |

**Installer:** run it. It installs for your Windows user only (no administrator rights) into
`%LOCALAPPDATA%\Programs\Shotboat`, adds a Start menu entry and starts Shotboat in the tray. A newer
installer upgrades in place; your settings, screenshots and library are kept.

**Portable:** put the exe anywhere and run it. Settings and the library live in the same places as
the installed app's, so you can switch between them.

Shotboat checks for updates once a day and offers new versions in a notification (installed
copies update with one click). You can turn that off in Settings.

> [!NOTE]
> The builds aren't code-signed yet, so SmartScreen may show "Windows protected your PC": click
> **More info**, then **Run anyway**. You can check that a file is the one built here with its
> SHA-256 checksum below.

**SHA-256** (also in `SHA256SUMS.txt`):

```
{sha256-setup}  Shotboat_{version}_x64-setup.exe
{sha256-portable}  Shotboat_{version}_x64-portable.exe
```

Check them in PowerShell: `(Get-FileHash .\Shotboat_{version}_x64-setup.exe).Hash`.

**Uninstall:** Settings > Apps > Shotboat. Your screenshots, settings and library index stay in
case you reinstall.

**Licenses:** Shotboat is MIT-licensed. Its built-in text recognition models are Ocrs models
(https://github.com/robertknight/ocrs-models), trained on the HierText dataset by Google Research,
licensed under CC BY-SA 4.0; see
[THIRD-PARTY-NOTICES.md](https://github.com/{repo}/blob/v{version}/THIRD-PARTY-NOTICES.md).

This build was made by GitHub Actions from the source code at tag `v{version}`.
Full history: [CHANGELOG.md](https://github.com/{repo}/blob/v{version}/CHANGELOG.md).
