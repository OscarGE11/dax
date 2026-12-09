; Inno Setup 6 per-user installer for daX (no admin privileges required).

#ifndef AppVersion
  #define AppVersion "0.4.1"
#endif

[Setup]
AppId={{9F7C2B61-4E53-4B7A-9B0E-3C1A6D8E4F20}
AppName=daX
AppVersion={#AppVersion}
AppPublisher=OscarGE11
AppPublisherURL=https://github.com/OscarGE11/dax
DefaultDirName={autopf}\daX
DefaultGroupName=daX
UninstallDisplayIcon={app}\dax.exe
PrivilegesRequired=lowest
ChangesAssociations=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
OutputDir=..\..\dist
OutputBaseFilename=daX-{#AppVersion}-windows-x86_64-setup
SetupIconFile=..\..\assets\app_icon.ico

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "mdassoc"; Description: "Register daX as a Markdown viewer (.md, .markdown)"; GroupDescription: "File associations:"

[Files]
Source: "..\..\target\release\dax.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\daX"; Filename: "{app}\dax.exe"; IconFilename: "{app}\dax.exe"
Name: "{autodesktop}\daX"; Filename: "{app}\dax.exe"; IconFilename: "{app}\dax.exe"; Tasks: desktopicon

[Registry]
; Per-user friendly app identity & icon for Windows Explorer "Open with" menu (HKCU, no admin required)
Root: HKCU; Subkey: "Software\Classes\Applications\dax.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "daX"; Flags: uninsdeletekey; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\Applications\dax.exe\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\dax.exe,0"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\Applications\dax.exe\shell\open"; ValueType: string; ValueName: ""; ValueData: "View in daX"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\Applications\dax.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\dax.exe"" ""%1"""; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\Applications\dax.exe\SupportedTypes"; ValueType: string; ValueName: ".md"; ValueData: ""; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\Applications\dax.exe\SupportedTypes"; ValueType: string; ValueName: ".markdown"; ValueData: ""; Tasks: mdassoc

; Per-user Markdown viewer registration (HKCU, no admin privileges required)
Root: HKCU; Subkey: "Software\Classes\daX.Markdown"; ValueType: string; ValueName: ""; ValueData: "Markdown Document (daX)"; Flags: uninsdeletekey; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\daX.Markdown\Application"; ValueType: string; ValueName: "ApplicationName"; ValueData: "daX"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\daX.Markdown\Application"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: "{app}\dax.exe,0"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\daX.Markdown\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\dax.exe,0"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\daX.Markdown\shell\open"; ValueType: string; ValueName: ""; ValueData: "View in daX"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\daX.Markdown\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\dax.exe"" ""%1"""; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: string; ValueName: "daX.Markdown"; ValueData: ""; Flags: uninsdeletevalue; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: string; ValueName: "daX.Markdown"; ValueData: ""; Flags: uninsdeletevalue; Tasks: mdassoc
Root: HKCU; Subkey: "Software\daX\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "daX"; Flags: uninsdeletekey; Tasks: mdassoc
Root: HKCU; Subkey: "Software\daX\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Fast native Rust terminal emulator and read-only Markdown viewer"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\daX\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: "{app}\dax.exe,0"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\daX\Capabilities\FileAssociations"; ValueType: string; ValueName: ".md"; ValueData: "daX.Markdown"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\daX\Capabilities\FileAssociations"; ValueType: string; ValueName: ".markdown"; ValueData: "daX.Markdown"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "daX"; ValueData: "Software\daX\Capabilities"; Flags: uninsdeletevalue; Tasks: mdassoc

[Run]
Filename: "{app}\dax.exe"; Description: "{cm:LaunchProgram,daX}"; Flags: nowait postinstall skipifsilent
