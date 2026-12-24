; Windows installer for yagura (Inno Setup 6). Built on GitHub Actions after
; building yagura.exe (see .github/workflows/release.yml):
;
;   ISCC windows\yagura.iss   ->  dist\yagura-windows-setup.exe
;
; The version comes from the exe's version resource, which build.rs fills in
; from Cargo.toml.

#define Exe AddBackslash(SourcePath) + "..\target\x86_64-pc-windows-msvc\release\yagura.exe"
#define AppVersion GetStringFileInfo(Exe, "ProductVersion")
#if AppVersion == ""
  #error target\x86_64-pc-windows-msvc\release\yagura.exe is missing or has no version resource
#endif

[Setup]
; Identifies the app across upgrades and to the uninstaller: never change it.
AppId={{96F8C1D3-CDFF-4D49-8072-53061FC9742F}
AppName=yagura
AppVersion={#AppVersion}
VersionInfoVersion={#GetVersionNumbersString(Exe)}
AppPublisher=tattsun
AppPublisherURL=https://github.com/tattsun/yagura
AppSupportURL=https://github.com/tattsun/yagura/issues
AppUpdatesURL=https://github.com/tattsun/yagura/releases/latest
; Per-user by default (%LOCALAPPDATA%\Programs\yagura, no UAC prompt); the
; first page offers an all-users install instead.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
; Inno Setup 6.7+ turns on Windows' RedirectionGuard for Setup's own process,
; and a non-elevated Setup passes it on to the yagura it launches at the end
; ([Run] below; postinstall/runasoriginaluser do not help when Setup was never
; elevated). That yagura and every shell under it would then refuse to follow
; junctions the user made. A shell that is reached through one, such as one that
; a package manager installed, would fail to start ("untrusted mount point")
; until yagura is restarted from the Start menu.
RedirectionGuard=no
DefaultDirName={autopf}\yagura
DisableProgramGroupPage=yes
; ConPTY needs Windows 10 1809.
MinVersion=10.0.17763
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\icon.ico
WizardSmallImageFile=..\assets\wizard-small.png
; Light or dark following the Windows setting.
WizardStyle=modern dynamic
UninstallDisplayIcon={app}\yagura.exe
ShowLanguageDialog=auto
Compression=lzma2/max
SolidCompression=yes
OutputDir=..\dist
OutputBaseFilename=yagura-windows-setup

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; A native-shell first tab (PowerShell / cmd) opens in yagura's own working
; directory, which would otherwise be the install folder. The shell expands
; %USERPROFILE% at launch, so this is right for all-users installs too.
Name: "{autoprograms}\yagura"; Filename: "{app}\yagura.exe"; WorkingDir: "%USERPROFILE%"
Name: "{autodesktop}\yagura"; Filename: "{app}\yagura.exe"; WorkingDir: "%USERPROFILE%"; Tasks: desktopicon

[Run]
Filename: "{app}\yagura.exe"; WorkingDir: "{%USERPROFILE}"; Description: "{cm:LaunchProgram,yagura}"; Flags: nowait postinstall skipifsilent
