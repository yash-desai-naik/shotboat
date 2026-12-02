; Shotboat installer (Inno Setup 6). Built by .github/workflows/release.yml:
;   ISCC /DAppVersion=1.2.3 /DSourceExe=..\target\release\shotboat.exe installer\shotboat.iss
; Installs for the current Windows user only (no administrator rights) into
; %LOCALAPPDATA%\Programs\Shotboat. %LOCALAPPDATA%\Shotboat is the app's own data (library index,
; thumbnails), so the program files stay out of it.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\target\release\shotboat.exe"
#endif

[Setup]
AppId={{6E0B5C1D-3F7A-4B8E-9D52-5A1C7E4F2B90}
AppName=Shotboat
AppVersion={#AppVersion}
AppVerName=Shotboat {#AppVersion}
AppPublisher=Yash Desai
AppPublisherURL=https://github.com/yash-desai-naik/shotboat
AppSupportURL=https://github.com/yash-desai-naik/shotboat/issues
AppUpdatesURL=https://github.com/yash-desai-naik/shotboat/releases
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\Shotboat
DefaultGroupName=Shotboat
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; Shotboat holds this mutex while it runs: Setup asks to close it before upgrading.
AppMutex=Shotboat.SingleInstance
CloseApplications=yes
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\shotboat.exe
UninstallDisplayName=Shotboat
OutputDir=..\target\installer
OutputBaseFilename=Shotboat_{#AppVersion}_x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
LicenseFile=..\LICENSE

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "autostart"; Description: "Start Shotboat when I sign in to Windows"; GroupDescription: "Startup:"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "shotboat.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"
Source: "..\THIRD-PARTY-NOTICES.md"; DestDir: "{app}"; DestName: "THIRD-PARTY-NOTICES.txt"

[Icons]
Name: "{autoprograms}\Shotboat"; Filename: "{app}\shotboat.exe"
Name: "{autodesktop}\Shotboat"; Filename: "{app}\shotboat.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\shotboat.exe"; Description: "{cm:LaunchProgram,Shotboat}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Stop a running Shotboat so its files can be removed.
Filename: "{app}\shotboat.exe"; Parameters: "--quit"; Flags: runhidden waituntilterminated; RunOnceId: "QuitShotboat"

[Registry]
; Start at sign-in, as Shotboat's own setting writes it. Silent updates leave it alone, so turning
; it off in Shotboat sticks.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Shotboat"; ValueData: """{app}\shotboat.exe"""; Tasks: autostart; Check: not WizardSilent
; Shotboat's own "Start at sign-in" entry: remove it with the app.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Shotboat"; Flags: uninsdeletevalue dontcreatekey
