; fisch-macro
; Copyright (C) 2026 Isara
; SPDX-License-Identifier: GPL-3.0-only
;
; Windows installer. Build it with installer\build.ps1, which builds the release exe first.
; Installs for the current user only, so it needs no admin rights.

#define AppName "Lurebound"
; The folders and file names keep the old name, so updates install over older copies and keep their settings.
#define AppFolder "fisch-macro"
#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

[Setup]
AppId={{7B3E2F4A-6C1D-4E8B-9A52-F1C0D3E6B9A7}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Isara
DefaultDirName={localappdata}\Programs\{#AppFolder}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
OutputDir=..\target\installer
OutputBaseFilename=fisch-macro-setup-{#AppVersion}
SetupIconFile=..\assets\icon\fisch-macro.ico
UninstallDisplayIcon={app}\fisch-macro.exe
UninstallDisplayName={#AppName}
Compression=lzma2/ultra
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=force
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Make a desktop shortcut"; GroupDescription: "Shortcuts:"

[Files]
Source: "..\target\release\fisch-macro.exe"; DestDir: "{app}"; Flags: ignoreversion
; The last page of the setup offers to open it.
Source: "README.txt"; DestDir: "{app}"; Flags: ignoreversion isreadme
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD_PARTY_LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; The shortcuts from before the rename.
Type: files; Name: "{autoprograms}\fisch-macro.lnk"
Type: files; Name: "{autodesktop}\fisch-macro.lnk"

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\fisch-macro.exe"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\fisch-macro.exe"; Tasks: desktopicon
Name: "{autoprograms}\{#AppName} README"; Filename: "{app}\README.txt"

[Run]
Filename: "{app}\fisch-macro.exe"; Description: "Open Lurebound now"; Flags: nowait postinstall skipifsilent
; A silent install is an update that ran at app start: open the app again by itself.
Filename: "{app}\fisch-macro.exe"; Flags: nowait runasoriginaluser; Check: WizardSilent

; Settings and the catch log live in %APPDATA%\fisch-macro and are kept on uninstall,
; so reinstalling or updating keeps the player's setup.
