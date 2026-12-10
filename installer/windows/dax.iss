; Inno Setup 6 per-user installer for daX (no admin privileges required).
; Styled to match the daX Graphite & Coral palette (#101113 / #191B1F / #34373D / #FF7849).

#ifndef AppVersion
  #define AppVersion "0.6.1"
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
WizardStyle=modern dark
WizardSizePercent=112
DisableWelcomePage=no
WizardImageFile=wizard-sidebar.bmp
WizardImageStretch=yes
WizardImageBackColor=$131110
WizardSmallImageFile=wizard-header.bmp
WizardSmallImageBackColor=$1F1B19
OutputDir=..\..\dist
OutputBaseFilename=daX-{#AppVersion}-windows-x86_64-setup
SetupIconFile=..\..\assets\app_icon.ico

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "mdassoc"; Description: "Register daX as a Markdown viewer (.md, .markdown)"; GroupDescription: "File associations:"
Name: "contextmenu"; Description: "Add ""Open in daX"" to Windows Explorer folder context menu"; GroupDescription: "Explorer integration:"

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

; Per-user Windows Explorer folder context menu ("Open in daX", HKCU, no admin privileges required)
Root: HKCU; Subkey: "Software\Classes\Directory\shell\daX"; ValueType: string; ValueName: ""; ValueData: "Open in daX"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\daX"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\dax.exe,0"; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\shell\daX\command"; ValueType: string; ValueName: ""; ValueData: """{app}\dax.exe"" ""%1"""; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\daX"; ValueType: string; ValueName: ""; ValueData: "Open in daX"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\daX"; ValueType: string; ValueName: "Icon"; ValueData: "{app}\dax.exe,0"; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\Directory\Background\shell\daX\command"; ValueType: string; ValueName: ""; ValueData: """{app}\dax.exe"" ""%V"""; Tasks: contextmenu

[Run]
Filename: "{app}\dax.exe"; Description: "{cm:LaunchProgram,daX}"; Flags: nowait postinstall skipifsilent

[Code]
const
  { daX Graphite & Coral palette in Win32 BGR ($00BBGGRR) }
  COL_BG          = $131110; { #101113 }
  COL_SURFACE     = $1F1B19; { #191B1F }
  COL_SURFACE_HI  = $2C2623; { #23262C }
  COL_BORDER      = $3D3734; { #34373D }
  COL_TEXT        = $F5F4F4; { #F4F4F5 }
  COL_MUTED       = $AAA1A1; { #A1A1AA }
  COL_CORAL       = $4978FF; { #FF7849 }
  COL_CORAL_HOVER = $648DFF; { #FF8D64 }
  COL_ON_ACCENT   = $131110; { #101113 }

var
  PrimaryBtnPanel: TPanel;
  PrimaryBtnLabel: TLabel;
  BackBtnPanel: TPanel;
  BackBtnLabel: TLabel;
  CancelBtnPanel: TPanel;
  CancelBtnLabel: TLabel;
  HeaderAccentBar: TPanel;
  FooterDivider: TPanel;
  FooterBar: TPanel;

function StripAccel(const S: string): string;
begin
  Result := S;
  StringChangeEx(Result, '&', '', True);
end;

procedure SyncButtons;
begin
  if PrimaryBtnPanel = nil then Exit;

  PrimaryBtnPanel.Visible := WizardForm.NextButton.Visible;
  PrimaryBtnPanel.Enabled := WizardForm.NextButton.Enabled;
  PrimaryBtnLabel.Caption := StripAccel(WizardForm.NextButton.Caption);
  if WizardForm.NextButton.Enabled then
  begin
    PrimaryBtnPanel.Color := COL_CORAL;
    PrimaryBtnLabel.Font.Color := COL_ON_ACCENT;
  end
  else
  begin
    PrimaryBtnPanel.Color := COL_BORDER;
    PrimaryBtnLabel.Font.Color := COL_MUTED;
  end;

  BackBtnPanel.Visible := WizardForm.BackButton.Visible;
  BackBtnPanel.Enabled := WizardForm.BackButton.Enabled;
  BackBtnLabel.Caption := StripAccel(WizardForm.BackButton.Caption);

  CancelBtnPanel.Visible := WizardForm.CancelButton.Visible;
  CancelBtnPanel.Enabled := WizardForm.CancelButton.Enabled;
  CancelBtnLabel.Caption := StripAccel(WizardForm.CancelButton.Caption);
end;

procedure OnPrimaryClick(Sender: TObject);
begin
  if WizardForm.NextButton.Visible and WizardForm.NextButton.Enabled then
  begin
    WizardForm.NextButton.OnClick(WizardForm.NextButton);
    SyncButtons;
  end;
end;

procedure OnBackClick(Sender: TObject);
begin
  if WizardForm.BackButton.Visible and WizardForm.BackButton.Enabled then
  begin
    WizardForm.BackButton.OnClick(WizardForm.BackButton);
    SyncButtons;
  end;
end;

procedure OnCancelClick(Sender: TObject);
begin
  if WizardForm.CancelButton.Visible and WizardForm.CancelButton.Enabled then
    WizardForm.CancelButton.OnClick(WizardForm.CancelButton);
end;

function CreateStyledBtn(RefBtn: TNewButton; BgCol, FgCol: TColor; BoldText: Boolean;
  ClickProc: TNotifyEvent; var OutLabel: TLabel): TPanel;
var
  P: TPanel;
  L: TLabel;
begin
  P := TPanel.Create(WizardForm);
  P.Parent := WizardForm;
  P.Left := RefBtn.Left;
  P.Top := RefBtn.Top;
  P.Width := RefBtn.Width;
  P.Height := RefBtn.Height + 2;
  P.BevelOuter := bvNone;
  P.ParentBackground := False;
  P.Color := BgCol;
  P.Cursor := crHand;
  P.OnClick := ClickProc;

  L := TLabel.Create(P);
  L.Parent := P;
  L.Align := alClient;
  L.Alignment := taCenter;
  L.Layout := tlCenter;
  L.Transparent := True;
  L.Caption := StripAccel(RefBtn.Caption);
  L.Font.Name := 'Segoe UI';
  L.Font.Size := 9;
  if BoldText then
    L.Font.Style := [fsBold];
  L.Font.Color := FgCol;
  L.Cursor := crHand;
  L.OnClick := ClickProc;

  { Keep native button alive off-screen for Enter/Esc keyboard shortcuts }
  RefBtn.Left := -500;
  OutLabel := L;
  Result := P;
end;

procedure InitializeWizard;
begin
  { Base surfaces matching daX }
  WizardForm.Color := COL_BG;
  WizardForm.Font.Name := 'Segoe UI';
  WizardForm.Font.Color := COL_TEXT;

  WizardForm.WelcomePage.Color := COL_BG;
  WizardForm.InnerPage.Color := COL_BG;
  WizardForm.FinishedPage.Color := COL_BG;
  WizardForm.MainPanel.Color := COL_SURFACE;
  WizardForm.MainPanel.ParentBackground := False;

  { Clean custom dividers instead of dated 3D bevels }
  WizardForm.Bevel.Visible := False;
  WizardForm.Bevel1.Visible := False;

  { 3px coral top accent stripe across inner header }
  HeaderAccentBar := TPanel.Create(WizardForm);
  HeaderAccentBar.Parent := WizardForm.MainPanel;
  HeaderAccentBar.Align := alTop;
  HeaderAccentBar.Height := 3;
  HeaderAccentBar.BevelOuter := bvNone;
  HeaderAccentBar.ParentBackground := False;
  HeaderAccentBar.Color := COL_CORAL;

  { Bottom surface bar behind buttons }
  FooterBar := TPanel.Create(WizardForm);
  FooterBar.Parent := WizardForm;
  FooterBar.Left := 0;
  FooterBar.Top := WizardForm.Bevel.Top;
  FooterBar.Width := WizardForm.ClientWidth;
  FooterBar.Height := WizardForm.ClientHeight - WizardForm.Bevel.Top;
  FooterBar.BevelOuter := bvNone;
  FooterBar.ParentBackground := False;
  FooterBar.Color := COL_SURFACE;

  FooterDivider := TPanel.Create(WizardForm);
  FooterDivider.Parent := FooterBar;
  FooterDivider.Align := alTop;
  FooterDivider.Height := 1;
  FooterDivider.BevelOuter := bvNone;
  FooterDivider.ParentBackground := False;
  FooterDivider.Color := COL_BORDER;

  { Typography hierarchy }
  WizardForm.WelcomeLabel1.Font.Color := COL_TEXT;
  WizardForm.WelcomeLabel2.Font.Color := COL_MUTED;
  WizardForm.PageNameLabel.Font.Color := COL_TEXT;
  WizardForm.PageDescriptionLabel.Font.Color := COL_MUTED;
  WizardForm.FinishedHeadingLabel.Font.Color := COL_TEXT;
  WizardForm.FinishedLabel.Font.Color := COL_MUTED;
  WizardForm.ReadyLabel.Font.Color := COL_MUTED;
  WizardForm.SelectDirLabel.Font.Color := COL_MUTED;
  WizardForm.SelectTasksLabel.Font.Color := COL_MUTED;
  WizardForm.DiskSpaceLabel.Font.Color := COL_MUTED;
  WizardForm.StatusLabel.Font.Color := COL_TEXT;
  WizardForm.FilenameLabel.Font.Color := COL_MUTED;

  { Styled daX buttons: coral primary (#FF7849 / #101113) + graphite secondary }
  PrimaryBtnPanel := CreateStyledBtn(
    WizardForm.NextButton, COL_CORAL, COL_ON_ACCENT, True,
    @OnPrimaryClick, PrimaryBtnLabel
  );
  BackBtnPanel := CreateStyledBtn(
    WizardForm.BackButton, COL_SURFACE_HI, COL_TEXT, False,
    @OnBackClick, BackBtnLabel
  );
  CancelBtnPanel := CreateStyledBtn(
    WizardForm.CancelButton, COL_SURFACE_HI, COL_MUTED, False,
    @OnCancelClick, CancelBtnLabel
  );

  PrimaryBtnPanel.BringToFront;
  BackBtnPanel.BringToFront;
  CancelBtnPanel.BringToFront;
  SyncButtons;
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  SyncButtons;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  SyncButtons;
end;
