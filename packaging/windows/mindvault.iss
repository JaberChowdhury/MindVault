; MindVault Windows installer (Inno Setup 6).
;
; UNSIGNED: there is no Authenticode certificate yet, so SmartScreen
; will warn ("Windows protected your PC" -> More info -> Run anyway),
; same as the plain .zip. Verify against SHA256SUMS first. When a
; certificate exists, sign the three .exe files AND this installer
; (Inno Setup: SignTool directive) -- do not fake signing before then.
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
VersionInfoVersion={#AppVersionNumeric}
VersionInfoProductName=MindVault
; Per-user install: no admin prompt (matches install.ps1), and an
; unsigned installer asking for elevation would look worse, not better.
PrivilegesRequired=lowest
DefaultDirName={autopf}\MindVault
DefaultGroupName=MindVault
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=mindvault-{#AppVersion}-windows-x86_64-setup
SetupIconFile={#SourceDir}\assets\icon\mindvault.ico
UninstallDisplayIcon={app}\markdown-editor.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
LicenseFile={#SourceDir}\LICENSE

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Files]
Source: "{#SourceDir}\markdown-editor.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\mindvault.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\mindvault-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\assets\icon\mindvault.ico"; DestDir: "{app}\assets\icon"; Flags: ignoreversion

[Icons]
Name: "{group}\MindVault"; Filename: "{app}\markdown-editor.exe"; IconFilename: "{app}\assets\icon\mindvault.ico"
Name: "{group}\Uninstall MindVault"; Filename: "{uninstallexe}"
Name: "{autodesktop}\MindVault"; Filename: "{app}\markdown-editor.exe"; IconFilename: "{app}\assets\icon\mindvault.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\markdown-editor.exe"; Description: "Launch MindVault"; Flags: nowait postinstall skipifsilent
