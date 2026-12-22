; TinkerCanvas installer (Inno Setup 6). Built by tools\package.ps1, which
; passes AppVersion, Stage (the folder of files to install) and Icon.
;
; A per-user install: no administrator rights. The program goes to
; %LOCALAPPDATA%\Programs\TinkerCanvas; configuration and log live in
; %APPDATA%\TinkerCanvas, which installing, updating and uninstalling never touch.

#define AppName "TinkerCanvas"
#define ExeName "tinkercanvas.exe"
#define HostClass "TinkerCanvasHost"
#define Mutex "Local\TinkerCanvas"

[Setup]
AppId={{6B0B5C7E-3D2A-4C55-9E0B-7C1F4E2B8A11}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=bVan!
AppPublisherURL=https://github.com/bVan566/tinkercanvas
AppSupportURL=https://github.com/bVan566/tinkercanvas/issues
AppUpdatesURL=https://github.com/bVan566/tinkercanvas/releases
AppCopyright=Copyright (c) 2026 bVan!
VersionInfoVersion={#AppVersion}
VersionInfoDescription={#AppName} Setup
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\{#ExeName}
SetupIconFile={#Icon}
OutputBaseFilename=tinkercanvas-{#AppVersion}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000

[Tasks]
Name: "startup"; Description: "Start {#AppName} when I sign in to Windows (you can change this later from its tray icon)"; Flags: unchecked dontinheritcheck
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#Stage}\{#ExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\made-with-slint.svg"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#ExeName}"; Comment: "Desktop widgets, Stealth Mode and Wallpaper Studio"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#ExeName}"; Tasks: desktopicon

[Registry]
; The same entry the tray's "Start with Windows" writes and reads.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#AppName}"; ValueData: """{app}\{#ExeName}"" --background"; Tasks: startup
; Removed on uninstall however it was turned on.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "{#AppName}"; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"; ValueType: none; ValueName: "{#AppName}"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#ExeName}"; Description: "Start {#AppName} now"; Flags: nowait postinstall skipifsilent
; A silent update starts it again if it was running.
Filename: "{app}\{#ExeName}"; Parameters: "--background"; Flags: nowait skipifnotsilent; Check: WasRunning

[UninstallRun]
; After closing it, before its files go: gives Windows its own screen saver and
; wallpaper back where those from TinkerCanvas are in use, and removes the
; screen saver's copy of the program. Settings and the library stay.
Filename: "{app}\{#ExeName}"; Parameters: "--uninstall"; Flags: runhidden waituntilterminated; RunOnceId: "GiveBack"

[Code]
var
  Running: Boolean;

{ Asks a running copy to exit as its tray's Exit does, so it saves first, and
  waits for it to finish. }
function CloseApp(): Boolean;
var
  Wnd: HWND;
  I: Integer;
begin
  Wnd := FindWindowByClassName('{#HostClass}');
  if Wnd <> 0 then begin
    Running := True;
    PostMessage(Wnd, 16 { WM_CLOSE }, 0, 0);
  end;
  I := 0;
  while CheckForMutexes('{#Mutex}') and (I < 100) do begin
    Sleep(100);
    I := I + 1;
  end;
  Result := not CheckForMutexes('{#Mutex}');
end;

function WasRunning(): Boolean;
begin
  Result := Running;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if CloseApp() then
    Result := ''
  else
    Result := '{#AppName} is still running. Exit it from its tray icon, then try again.';
end;

function InitializeUninstall(): Boolean;
begin
  Result := CloseApp();
  if not Result then
    MsgBox('{#AppName} is still running. Exit it from its tray icon, then try again.', mbError, MB_OK);
end;
