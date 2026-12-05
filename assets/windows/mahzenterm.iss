; Windows installer (Inno Setup 6). Built by .github/workflows/release.yml:
;   ISCC /DAppVersion=1.2.3 /DStageDir=<folder with the files> /DOutDir=<folder> assets\windows\mahzenterm.iss
; Per-user install, so no administrator rights are needed.

[Setup]
; Never change AppId: upgrades and uninstall find the previous version by it.
AppId={{3E46F5DD-3325-46A7-9A69-2D14D4343425}
AppName=MahzenTerm
AppVersion={#AppVersion}
AppPublisher=MahzenTerm
AppPublisherURL=https://github.com/nuricanozturk01/mahzen-term
DefaultDirName={autopf}\MahzenTerm
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
; Tells running programs (Explorer) that PATH changed.
ChangesEnvironment=yes
OutputDir={#OutDir}
OutputBaseFilename=mahzenterm-{#AppVersion}-x86_64-setup
SetupIconFile=..\icon\mahzenterm.ico
UninstallDisplayIcon={app}\mahzenterm.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "addtopath"; Description: "Add MahzenTerm to PATH (type tf in any terminal)"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; tf.exe, conpty.dll and OpenConsole.exe must stay next to mahzenterm.exe.
Source: "{#StageDir}\mahzenterm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\tf.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\conpty.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\OpenConsole.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-APACHE"; DestDir: "{app}"
Source: "..\..\LICENSE-MIT"; DestDir: "{app}"

[Icons]
Name: "{autoprograms}\MahzenTerm"; Filename: "{app}\mahzenterm.exe"
Name: "{autodesktop}\MahzenTerm"; Filename: "{app}\mahzenterm.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\mahzenterm.exe"; Description: "{cm:LaunchProgram,MahzenTerm}"; Flags: nowait postinstall skipifsilent

[Code]
const
  EnvKey = 'Environment';

// The user's PATH without any entry for Dir; every other entry stays as it was.
function PathWithout(Path, Dir: string): string;
var
  Rest, Item: string;
  P: Integer;
begin
  Result := '';
  Rest := Path;
  while Rest <> '' do
  begin
    P := Pos(';', Rest);
    if P = 0 then P := Length(Rest) + 1;
    Item := Copy(Rest, 1, P - 1);
    Delete(Rest, 1, P);
    if (Item <> '') and (CompareText(RemoveBackslashUnlessRoot(Item), Dir) <> 0) then
    begin
      if Result <> '' then Result := Result + ';';
      Result := Result + Item;
    end;
  end;
end;

procedure SetOnPath(Add: Boolean);
var
  Path, Dir: string;
begin
  Dir := ExpandConstant('{app}');
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
  begin
    // A value that exists but cannot be read must not be overwritten.
    if RegValueExists(HKCU, EnvKey, 'Path') then exit;
    Path := '';
  end;
  Path := PathWithout(Path, Dir);
  if Add then
  begin
    if Path <> '' then Path := Path + ';';
    Path := Path + Dir;
  end;
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Path);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    SetOnPath(True);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    SetOnPath(False);
end;
