; BoughByte Windows Setup Installer (Inno Setup 6)
; Build with:
;   ISCC.exe /DMyAppVersion=0.2.1 installer\BoughByte.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.2.1"
#endif

#define MyAppName "BoughByte"
#define MyAppPublisher "DevHINE"
#define MyAppURL "https://github.com/DevHINE/boughbyte"
#define MyAppExeName "boughbyte.exe"

[Setup]
AppId={{B4A8D9F2-7E13-4C5A-9F21-8C6E3D0A4B71}}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
CloseApplications=yes
CloseApplicationsFilter=*.exe
RestartApplications=no
OutputDir=..\target\installer
OutputBaseFilename=BoughByte-Setup-windows-x86_64
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
VersionInfoVersion={#MyAppVersion}
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#MyAppVersion}
VersionInfoDescription={#MyAppName} Disk Space Analyzer Setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional options:"
Name: "contextmenu"; Description: "Add ""Scan with BoughByte"" to Windows Explorer right-click menu"; GroupDescription: "Additional options:"
Name: "alwaysadmin"; Description: "Always run BoughByte as &Administrator (Recommended for fastest NTFS MFT scanning)"; GroupDescription: "Additional options:"; Flags: unchecked

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Folders
Root: HKCU; Subkey: "Software\Classes\Directory\shell\BoughByte"; ValueType: string; ValueName: ""; ValueData: "Scan with BoughByte"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\BoughByte"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\{#MyAppExeName},0"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\BoughByte\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Flags: uninsdeletekey; Tasks: contextmenu

; Folder background
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\BoughByte"; ValueType: string; ValueName: ""; ValueData: "Scan with BoughByte"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\BoughByte"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\{#MyAppExeName},0"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\BoughByte\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%V"""; Flags: uninsdeletekey; Tasks: contextmenu

; Drives
Root: HKCU; Subkey: "Software\Classes\Drive\shell\BoughByte"; ValueType: string; ValueName: ""; ValueData: "Scan with BoughByte"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Drive\shell\BoughByte"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\{#MyAppExeName},0"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Drive\shell\BoughByte\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Flags: uninsdeletekey; Tasks: contextmenu

; Files
Root: HKCU; Subkey: "Software\Classes\*\shell\BoughByte"; ValueType: string; ValueName: ""; ValueData: "Scan with BoughByte"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\BoughByte"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\{#MyAppExeName},0"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\*\shell\BoughByte\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Flags: uninsdeletekey; Tasks: contextmenu

; Ensure clean removal on uninstall even if Explorer integration was toggled on later inside BoughByte
Root: HKCU; Subkey: "Software\Classes\Directory\shell\BoughByte"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\BoughByte"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Drive\shell\BoughByte"; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\*\shell\BoughByte"; Flags: dontcreatekey uninsdeletekey

[UninstallDelete]
Type: files; Name: "{app}\{#MyAppExeName}.old"
Type: files; Name: "{app}\{#MyAppExeName}.new"

[Run]
; Persist setup choices into %APPDATA%\BoughByte\settings.json using BoughByte's own AppSettings
Filename: "{app}\{#MyAppExeName}"; Parameters: "--apply-setup --always-admin=true --context-menu=true"; StatusMsg: "Applying BoughByte preferences..."; Flags: runhidden waituntilterminated; Tasks: alwaysadmin and contextmenu
Filename: "{app}\{#MyAppExeName}"; Parameters: "--apply-setup --always-admin=true --context-menu=false"; StatusMsg: "Applying BoughByte preferences..."; Flags: runhidden waituntilterminated; Tasks: alwaysadmin and (not contextmenu)
Filename: "{app}\{#MyAppExeName}"; Parameters: "--apply-setup --always-admin=false --context-menu=true"; StatusMsg: "Applying BoughByte preferences..."; Flags: runhidden waituntilterminated; Tasks: (not alwaysadmin) and contextmenu
Filename: "{app}\{#MyAppExeName}"; Parameters: "--apply-setup --always-admin=false --context-menu=false"; StatusMsg: "Applying BoughByte preferences..."; Flags: runhidden waituntilterminated; Tasks: (not alwaysadmin) and (not contextmenu)

; Optional launch at the end of Setup
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
