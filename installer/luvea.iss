; Luvea's installer. Built by scripts/build-installer.ps1, which passes
; AppVersion, Arch (x64 or x86) and Exe.

#define AppId "{{B3D8F1E6-0C47-4E1B-8A5D-2F96C7E4A013}"
; What Luvea was called up to 0.1.0. Installing Luvea replaces it.
#define OldName "Zipline"
#define OldKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\{7C0E4B0B-52D5-4C0E-9A53-6B1C3A5B7F21}_is1"
#define RunKey "Software\Microsoft\Windows\CurrentVersion\Run"

[Setup]
AppId={#AppId}
AppName=Luvea
AppVersion={#AppVersion}
AppPublisher=Luvea contributors
AppPublisherURL=https://github.com/Rumon360/luvea
AppSupportURL=https://github.com/Rumon360/luvea/issues
VersionInfoVersion={#AppVersion}
; For this user only, so Windows doesn't ask for an administrator.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Luvea
DisableDirPage=auto
DisableProgramGroupPage=yes
; Both use 32-bit install mode, so either can replace or remove the other.
#if Arch == "x64"
ArchitecturesAllowed=x64compatible
#else
ArchitecturesAllowed=x86compatible
#endif
MinVersion=10.0
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\crates\luvea\assets\luvea.ico
UninstallDisplayIcon={app}\luvea.exe
; Luvea is stopped below. It has no window to close when it is by the clock.
CloseApplications=no
OutputDir=..\target\installer
OutputBaseFilename=Luvea-{#AppVersion}-{#Arch}-setup

[Tasks]
Name: desktop; Description: "Add a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "luvea.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\target\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Luvea"; Filename: "{app}\luvea.exe"; AppUserModelID: "Luvea.Luvea"
Name: "{autodesktop}\Luvea"; Filename: "{app}\luvea.exe"; AppUserModelID: "Luvea.Luvea"; Tasks: desktop

[Registry]
; Set by "Start with Windows" in Luvea. Only removes it when uninstalling.
Root: HKCU; Subkey: "{#RunKey}"; ValueType: none; ValueName: "Luvea"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\luvea.exe"; Description: "Open Luvea"; Flags: nowait postinstall skipifsilent
; An update from inside Luvea is silent and opens the new one.
Filename: "{app}\luvea.exe"; Flags: nowait; Check: IsUpdate

[Code]
function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|no}') = 'yes';
end;

// Downloads are saved as they arrive, so stopping Luvea loses nothing.
procedure Stop(Exe: String);
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM ' + Exe, '', SW_HIDE, ewWaitUntilTerminated, Code);
  if Code = 0 then
    Sleep(500);
end;

// Luvea moves the downloads and settings itself when it first opens.
procedure ReplaceOldApp;
var
  Uninstaller, Command: String;
  Code: Integer;
  StartsWithWindows: Boolean;
begin
  if not RegQueryStringValue(HKCU, '{#OldKey}', 'UninstallString', Uninstaller) then
    Exit;
  Stop('{#LowerCase(OldName)}.exe');
  StartsWithWindows := RegValueExists(HKCU, '{#RunKey}', '{#OldName}');
  if Exec(RemoveQuotes(Uninstaller), '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART', '', SW_HIDE, ewWaitUntilTerminated, Code)
    and (Code = 0) and StartsWithWindows then
  begin
    Command := '"' + ExpandConstant('{app}\luvea.exe') + '" --hidden';
    RegWriteStringValue(HKCU, '{#RunKey}', 'Luvea', Command);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Stop('luvea.exe');
  ReplaceOldApp;
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    Stop('luvea.exe');
end;
