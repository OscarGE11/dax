; Inno Setup 6 per-user installer for daX (no admin privileges required).

#ifndef AppVersion
  #define AppVersion "0.3.0"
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
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
OutputDir=..\..\dist
OutputBaseFilename=daX-{#AppVersion}-windows-x86_64-setup
SetupIconFile=..\..\dist\app_icon.ico

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\target\release\dax.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\daX"; Filename: "{app}\dax.exe"
Name: "{autodesktop}\daX"; Filename: "{app}\dax.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\dax.exe"; Description: "{cm:LaunchProgram,daX}"; Flags: nowait postinstall skipifsilent
