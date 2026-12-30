; Zipline's installer. Built by scripts/build-installer.ps1, which passes
; AppVersion, Arch (x64 or x86) and Exe.

#define AppId "{{7C0E4B0B-52D5-4C0E-9A53-6B1C3A5B7F21}"

[Setup]
AppId={#AppId}
AppName=Zipline
AppVersion={#AppVersion}
AppPublisher=Zipline contributors
AppPublisherURL=https://github.com/Rumon360/zipline
AppSupportURL=https://github.com/Rumon360/zipline/issues
VersionInfoVersion={#AppVersion}
; For this user only, so Windows doesn't ask for an administrator.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Zipline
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
SetupIconFile=..\crates\zipline\assets\zipline.ico
UninstallDisplayIcon={app}\zipline.exe
; Zipline is stopped below. It has no window to close when it is by the clock.
CloseApplications=no
OutputDir=..\target\installer
OutputBaseFilename=Zipline-{#AppVersion}-{#Arch}-setup

[Tasks]
Name: desktop; Description: "Add a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "zipline.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\target\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Zipline"; Filename: "{app}\zipline.exe"; AppUserModelID: "Zipline.Zipline"
Name: "{autodesktop}\Zipline"; Filename: "{app}\zipline.exe"; AppUserModelID: "Zipline.Zipline"; Tasks: desktop

[Registry]
; Set by "Start with Windows" in Zipline. Only removes it when uninstalling.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Zipline"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\zipline.exe"; Description: "Open Zipline"; Flags: nowait postinstall skipifsilent

[Code]
// Downloads are saved as they arrive, so stopping Zipline loses nothing.
procedure StopZipline;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM zipline.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  if Code = 0 then
    Sleep(500);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopZipline;
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    StopZipline;
end;
