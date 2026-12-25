; Windows installer for yagura (Inno Setup 6). Built on GitHub Actions after
; building yagura.exe (see .github/workflows/release.yml):
;
;   ISCC windows\yagura.iss   ->  dist\yagura-windows-setup.exe
;
; The version comes from the exe's version resource, which build.rs fills in
; from Cargo.toml. The tests (test-installer.ps1) build one with a debug yagura.exe:
; /DProfile=debug.

#ifndef Profile
  #define Profile "release"
#endif
#define Exe AddBackslash(SourcePath) + "..\target\x86_64-pc-windows-msvc\" + Profile + "\yagura.exe"
#define AppVersion GetStringFileInfo(Exe, "ProductVersion")
#if AppVersion == ""
  #error yagura.exe is missing in target\x86_64-pc-windows-msvc, or has no version resource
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
; ([Run] and /RELAUNCH=1 below; postinstall/runasoriginaluser do not help when
; Setup was never elevated). That yagura and every shell under it would then refuse to follow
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
Source: "..\assets\icon.ico"; DestDir: "{app}"; DestName: "yagura.ico"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; A native-shell first tab (PowerShell / cmd) opens in yagura's own working
; directory, which would otherwise be the install folder. The shell expands
; %USERPROFILE% at launch, so this is right for all-users installs too.
Name: "{autoprograms}\yagura"; Filename: "{app}\yagura.exe"; WorkingDir: "%USERPROFILE%"
Name: "{autodesktop}\yagura"; Filename: "{app}\yagura.exe"; WorkingDir: "%USERPROFILE%"; Tasks: desktopicon

[Registry]
; Who notifications are from (src/toast/windows.rs), by the name and the icon that they
; have then. From somebody who is not registered, Windows shows none. HKA is the user, or
; all of them. The shortcuts do not have this AppUserModelID: yagura would have to run with
; it as well then, and to the taskbar, one that is pinned already would be another program.
#define Identity "Software\Classes\AppUserModelId\BettaLab.yagura"
Root: HKA; Subkey: "{#Identity}"; ValueType: string; ValueName: "DisplayName"; ValueData: "yagura"; Flags: uninsdeletekey
Root: HKA; Subkey: "{#Identity}"; ValueType: string; ValueName: "IconUri"; ValueData: "{app}\yagura.ico"

[Run]
Filename: "{app}\yagura.exe"; WorkingDir: "{%USERPROFILE}"; Description: "{cm:LaunchProgram,yagura}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; The new version that a yagura has downloaded, and what it remembers about updates
; (src/update/store.rs). And the tabs and folders that were open (src/restore.rs), whose
; names may be nobody else's business. Everything else that it has written down stays, for
; somebody who installs it again. An installation for all users only gets told about new
; versions. It has nothing there but a few lines for each user, and an administrator
; should not delete anything in a folder that others can change.
Type: filesandordirs; Name: "{localappdata}\yagura\updates"; Check: not IsAdminInstallMode
Type: filesandordirs; Name: "{localappdata}\yagura\restore"; Check: not IsAdminInstallMode

[Code]
{ Two parameters for a yagura that updates itself: it starts the installer of the new
  version, ends, and leaves the rest to it. Without them, nothing here does anything.

  /UPDATE=1    Waits until yagura.exe is not in use any more. If it still is after 30
               seconds, Setup changes nothing and ends with exit code 7.
  /RELAUNCH=1  In the end, starts the yagura.exe in the folder that /DIR says. Also if
               Setup has failed, with the old one then: somebody who has asked for a
               restart gets a yagura back in any case.

  The versions that people have installed call the installers of all later ones like
  this. So what these two mean cannot change any more. }

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Exe: String;
  Attempt: Integer;
  Stream: TFileStream;
begin
  Result := '';
  if ExpandConstant('{param:UPDATE|0}') <> '1' then
    exit;
  Exe := ExpandConstant('{app}\yagura.exe');
  for Attempt := 1 to 60 do begin
    { It is missing if the power went off while an earlier one was replacing it. }
    if not FileExists(Exe) then
      exit;
    try
      { Windows does not let anybody write to a program that runs. }
      Stream := TFileStream.Create(Exe, fmOpenReadWrite or fmShareExclusive);
      Stream.Free;
      exit;
    except
      Sleep(500);
    end;
  end;
  { Only for the log: an update shows no messages. }
  Result := 'yagura.exe is still in use.';
end;

procedure DeinitializeSetup;
var
  Dir: String;
  Error: Integer;
begin
  if ExpandConstant('{param:RELAUNCH|0}') <> '1' then
    exit;
  Dir := ExpandConstant('{param:DIR}');
  if Dir = '' then
    exit;
  if not Exec(AddBackslash(Dir) + 'yagura.exe', '', ExpandConstant('{%USERPROFILE}'),
              SW_SHOWNORMAL, ewNoWait, Error) then
    Log('Could not start yagura again: ' + SysErrorMessage(Error));
end;
