; MindVault Windows installer (Inno Setup 6).
;
; Per-user install, no admin: %LOCALAPPDATA%\Programs\MindVault --
; the exact directory install.ps1 uses and the in-app updater
; (update pill) replaces binaries in, so installer / install.ps1 /
; auto-update all converge on one install. Upgrades replace in place
; (stable AppId); a running MindVault is asked to close via Restart
; Manager and is NOT auto-restarted by the installer.
;
; Optional tasks (all user-chosen, none forced):
;   desktopicon  desktop shortcut            (unchecked)
;   mdassoc      offer MindVault for .md/.markdown via
;                OpenWithProgids + Capabilities/RegisteredApplications
;                (unchecked; registers as an *option* in Windows
;                Default Apps, never hijacks the current default)
;   addtopath    add install dir to the user PATH for the CLI
;                (checked, matching install.ps1; removed on uninstall)
;
; Uninstall removes the binaries, shortcuts, registry entries, the
; PATH entry and updater leftovers (*.old) from the install dir.
; It deliberately does NOT touch vaults or app config/data dirs.
;
; UNSIGNED unless signing is configured in CI (docs/signing.md):
; SmartScreen may warn ("Windows protected your PC" -> More info ->
; Run anyway), same as the plain .zip. Verify against SHA256SUMS.
;
; Built by packaging/windows/make-installer.ps1 in the release
; workflow, which passes:
;   /DAppVersion=v0.0.2            (release tag, used in the file name)
;   /DAppVersionNumeric=0.0.2      (VersionInfoVersion, must be numeric)
;   /DSourceDir=<dist\mindvault-v0.0.2-windows-x86_64>
;   /DOutputDir=<dist>
; SourceDir is the packaged zip staging dir: the three .exe files,
; README.md, LICENSE and assets\icon\mindvault.ico.

#ifndef AppVersion
  #define AppVersion "v0.0.0"
#endif
#ifndef AppVersionNumeric
  #define AppVersionNumeric "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\mindvault-" + AppVersion + "-windows-x86_64"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

[Setup]
; Fixed AppId: keep stable across versions so upgrades replace in place.
AppId={{8F3A6C21-4B7E-4D2A-9C15-6E2B8A41F0D7}
AppName=MindVault
AppVersion={#AppVersion}
AppPublisher=MindVault Contributors
AppPublisherURL=https://github.com/JaberChowdhury/MindVault
AppSupportURL=https://github.com/JaberChowdhury/MindVault/issues
AppUpdatesURL=https://github.com/JaberChowdhury/MindVault/releases
VersionInfoVersion={#AppVersionNumeric}
VersionInfoProductName=MindVault
; Per-user install: no admin prompt (matches install.ps1), and an
; unsigned installer asking for elevation would look worse, not better.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\MindVault
DefaultGroupName=MindVault
DisableProgramGroupPage=yes
UsePreviousAppDir=yes
DirExistsWarning=no
; Ask a running MindVault to close before replacing its binaries;
; never restart it from the installer (the update pill owns restarts).
CloseApplications=yes
RestartApplications=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=mindvault-{#AppVersion}-windows-x86_64-setup
SetupIconFile={#SourceDir}\assets\icon\mindvault.ico
UninstallDisplayIcon={app}\mindvault.ico
UninstallDisplayName=MindVault
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
LicenseFile={#SourceDir}\LICENSE
; Notify Explorer when the optional .md association is (un)registered
; and when the user PATH changes.
ChangesAssociations=yes
ChangesEnvironment=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked
Name: "mdassoc"; Description: "Offer MindVault as an app for .md / .markdown files (choose it in Windows Default Apps; does not change your current default)"; GroupDescription: "File association:"; Flags: unchecked
Name: "addtopath"; Description: "Add MindVault to my user PATH (mindvault CLI in new terminals)"; GroupDescription: "Command line:"

[Files]
Source: "{#SourceDir}\markdown-editor.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\mindvault.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\mindvault-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
; Icon at the install root (same layout install.ps1 creates) plus the
; assets\ path the zip ships, so shortcuts/updater agree either way.
Source: "{#SourceDir}\assets\icon\mindvault.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\assets\icon\mindvault.ico"; DestDir: "{app}\assets\icon"; Flags: ignoreversion

[Icons]
; Start Menu shortcut at Programs\MindVault.lnk, exactly where
; install.ps1 puts it, so the two install routes don't duplicate.
Name: "{userprograms}\MindVault"; Filename: "{app}\markdown-editor.exe"; WorkingDir: "{app}"; IconFilename: "{app}\mindvault.ico"; Comment: "MindVault - Obsidian-style markdown vault"
Name: "{group}\Uninstall MindVault"; Filename: "{uninstallexe}"
Name: "{autodesktop}\MindVault"; Filename: "{app}\markdown-editor.exe"; WorkingDir: "{app}"; IconFilename: "{app}\mindvault.ico"; Comment: "MindVault - Obsidian-style markdown vault"; Tasks: desktopicon

[Registry]
; Optional .md association (task mdassoc, unchecked by default).
; OpenWithProgids + Capabilities makes MindVault *available* in
; "Open with" / Default Apps without taking over the extension.
; All HKCU (per-user, no admin); Inno removes these on uninstall.
Root: HKCU; Subkey: "Software\Classes\MindVault.Markdown"; ValueType: string; ValueName: ""; ValueData: "Markdown Document"; Flags: uninsdeletekey; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\MindVault.Markdown\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\mindvault.ico,0"; Flags: uninsdeletekey; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\MindVault.Markdown\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\markdown-editor.exe"" ""%1"""; Flags: uninsdeletekey; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: string; ValueName: "MindVault.Markdown"; ValueData: ""; Flags: uninsdeletevalue; Tasks: mdassoc
Root: HKCU; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: string; ValueName: "MindVault.Markdown"; ValueData: ""; Flags: uninsdeletevalue; Tasks: mdassoc
Root: HKCU; Subkey: "Software\MindVault\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "MindVault"; Flags: uninsdeletekey; Tasks: mdassoc
Root: HKCU; Subkey: "Software\MindVault\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Obsidian-style markdown vault"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\MindVault\Capabilities\FileAssociations"; ValueType: string; ValueName: ".md"; ValueData: "MindVault.Markdown"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\MindVault\Capabilities\FileAssociations"; ValueType: string; ValueName: ".markdown"; ValueData: "MindVault.Markdown"; Tasks: mdassoc
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "MindVault"; ValueData: "Software\MindVault\Capabilities"; Flags: uninsdeletevalue; Tasks: mdassoc

[UninstallDelete]
; Updater staging leftovers and the assets copy; vaults/config live
; outside {app} and are never touched.
Type: files; Name: "{app}\*.old"
Type: filesandordirs; Name: "{app}\assets"
Type: dirifempty; Name: "{app}"

[Run]
Filename: "{app}\markdown-editor.exe"; Description: "Launch MindVault"; Flags: nowait postinstall skipifsilent

[Code]
// User PATH add/remove for the addtopath task (HKCU\Environment).
// Idempotent: re-running the installer never duplicates the entry,
// and uninstall removes exactly the entry this installer added.
const
  EnvKey = 'Environment';

function NormalizePathEntry(S: String): String;
begin
  Result := LowerCase(Trim(S));
  while (Length(Result) > 1) and (Result[Length(Result)] = '\') do
    Delete(Result, Length(Result), 1);
end;

function PathContains(PathValue, Entry: String): Boolean;
var
  Rest, Part: String;
  P: Integer;
begin
  Result := False;
  Rest := PathValue;
  while Rest <> '' do
  begin
    P := Pos(';', Rest);
    if P = 0 then
    begin
      Part := Rest;
      Rest := '';
    end
    else
    begin
      Part := Copy(Rest, 1, P - 1);
      Rest := Copy(Rest, P + 1, MaxInt);
    end;
    if NormalizePathEntry(Part) = NormalizePathEntry(Entry) then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

procedure EnvAddPath(Entry: String);
var
  PathValue: String;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', PathValue) then
    PathValue := '';
  if PathContains(PathValue, Entry) then
    Exit;
  if (PathValue <> '') and (PathValue[Length(PathValue)] <> ';') then
    PathValue := PathValue + ';';
  PathValue := PathValue + Entry;
  RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', PathValue);
end;

procedure EnvRemovePath(Entry: String);
var
  PathValue, Rest, Part, NewValue: String;
  P: Integer;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', PathValue) then
    Exit;
  NewValue := '';
  Rest := PathValue;
  while Rest <> '' do
  begin
    P := Pos(';', Rest);
    if P = 0 then
    begin
      Part := Rest;
      Rest := '';
    end
    else
    begin
      Part := Copy(Rest, 1, P - 1);
      Rest := Copy(Rest, P + 1, MaxInt);
    end;
    if (Trim(Part) <> '') and
       (NormalizePathEntry(Part) <> NormalizePathEntry(Entry)) then
    begin
      if NewValue <> '' then
        NewValue := NewValue + ';';
      NewValue := NewValue + Part;
    end;
  end;
  if NewValue <> PathValue then
    RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', NewValue);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    EnvAddPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  // Remove the PATH entry regardless of the task state recorded at
  // install time: harmless if absent, clean if present.
  if CurUninstallStep = usPostUninstall then
    EnvRemovePath(ExpandConstant('{app}'));
end;
