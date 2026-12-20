; Inno Setup script for the Boo installer. Built by scripts/package-windows.sh:
;   iscc /DBooVersion=<version> /DFileVersion=<x.y.z, no pre-release> /DBinDir=<folder with boo-gui.exe, boo.exe>
;        /DOutputName=<file name without .exe> /DArch=<x64compatible|arm64>
;        /DOutputDir=<folder> packaging\windows\boo.iss
;
; Installs for the current user only (no admin rights) into
; %LOCALAPPDATA%\Programs\Boo, so Boo's own updater can swap the exes in place.
; Adds that folder to the user's PATH for `boo` in any shell. Leaves ~/.boo
; (settings, session) alone on uninstall.

#ifndef BooVersion
  #error Pass /DBooVersion=<version>
#endif
#ifndef BinDir
  #error Pass /DBinDir=<folder with boo-gui.exe and boo.exe>
#endif
#ifndef FileVersion
  #define FileVersion BooVersion
#endif
#ifndef OutputName
  #define OutputName "boo-" + BooVersion + "-setup"
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef Arch
  #define Arch "x64compatible"
#endif

[Setup]
; Never change the AppId: Windows tells installs of Boo apart by it.
AppId={{6B0F3C59-2B7E-4D35-9E0C-3A1C2C7B6B11}
AppName=Boo
AppVersion={#BooVersion}
AppVerName=Boo {#BooVersion}
AppPublisher=Boo
AppPublisherURL=https://github.com/ph1p/boo
AppSupportURL=https://github.com/ph1p/boo/issues
AppUpdatesURL=https://github.com/ph1p/boo/releases
VersionInfoVersion={#FileVersion}
PrivilegesRequired=lowest
DefaultDirName={autopf}\Boo
DefaultGroupName=Boo
DisableProgramGroupPage=yes
DisableDirPage=auto
ArchitecturesAllowed={#Arch}
ArchitecturesInstallIn64BitMode={#Arch}
ChangesEnvironment=yes
CloseApplications=yes
RestartApplications=no
SetupIconFile=boo.ico
UninstallDisplayIcon={app}\boo.ico
UninstallDisplayName=Boo
LicenseFile=..\..\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename={#OutputName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addtopath"; Description: "Add the boo command to PATH"; GroupDescription: "Command line:"

[Files]
Source: "{#BinDir}\boo-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\boo.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "boo.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[InstallDelete]
; Programs that older releases shipped next to boo-gui.exe.
Type: files; Name: "{app}\boo-mcp.exe"
Type: files; Name: "{app}\boo-headless.exe"
Type: files; Name: "{app}\boo-server.exe"

[UninstallDelete]
; Old exes the updater moved aside while they ran.
Type: files; Name: "{app}\.*.old"
Type: files; Name: "{app}\.*.new"

[Icons]
Name: "{autoprograms}\Boo"; Filename: "{app}\boo-gui.exe"; IconFilename: "{app}\boo.ico"
Name: "{autodesktop}\Boo"; Filename: "{app}\boo-gui.exe"; IconFilename: "{app}\boo.ico"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
Filename: "{app}\boo-gui.exe"; Description: "{cm:LaunchProgram,Boo}"; Flags: nowait postinstall skipifsilent

[Code]
// Whether the user's PATH lacks Dir.
function NeedsAddPath(Dir: string): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

// Takes the install folder out of the user's PATH again.
procedure RemovePath(Dir: string);
var
  Path: string;
  At: Integer;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    exit;
  Path := ';' + Path + ';';
  At := Pos(';' + Uppercase(Dir) + ';', Uppercase(Path));
  if At = 0 then
    exit;
  Delete(Path, At, Length(Dir) + 1);
  Path := Copy(Path, 2, Length(Path) - 2);
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemovePath(ExpandConstant('{app}'));
end;
