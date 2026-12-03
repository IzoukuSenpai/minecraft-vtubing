; Minecraft VTubing - Inno Setup 6 script.
; Developed by AzurHOSTS (https://azurhosts.com), powered by AzurWare.fr.
; Build: iscc /DAppVersion=0.3.0 installer\minecraft-vtubing.iss
; Paths are relative to this script.
;
; Single elevation: this installer. The app never runs elevated.
;
; The installer is elevated because the virtual camera DLL is loaded by the
; Windows Frame Server service (LocalService): it must live in Program Files
; and be registered under HKLM. Everything (app, DLL, setup helper) is
; installed in Program Files so that no elevated step ever runs a file that a
; standard user can replace.
;
; The installer writes NO registry key for the camera itself: the only audited
; route is "mcv-vcam-setup.exe install" / "uninstall", which takes no free
; argument and derives every path from its own location. The camera class is
; {D70BF222-594A-4E9D-B960-86E17ACF209F} (mcv_ipc::ids::VCAM_CLSID_STR).

#ifndef AppVersion
  #error AppVersion is required: iscc /DAppVersion=x.y.z minecraft-vtubing.iss
#endif

#define AppName "Minecraft VTubing"
#define AppExeName "minecraft-vtubing.exe"
#define SetupExeName "mcv-vcam-setup.exe"
#define CameraDllName "mcv_vcam.dll"
; Uninstall key of this AppId (also used to detect an older per-user install).
#define UninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\{7E354790-48EE-444F-9AFC-3BA8FA14D00A}_is1"

[Setup]
AppId={{7E354790-48EE-444F-9AFC-3BA8FA14D00A}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=AzurHOSTS
AppPublisherURL=https://azurhosts.com
AppSupportURL=https://github.com/IzoukuSenpai/minecraft-vtubing
VersionInfoVersion={#AppVersion}
; Machine-wide install, one UAC prompt, at install time only.
PrivilegesRequired=admin
DefaultDirName={autopf}\{#AppName}
; The trusted path must stay under Program Files: no custom directory.
DisableDirPage=yes
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; Windows 11, 64-bit only (MFCreateVirtualCamera).
MinVersion=10.0.22000
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\LICENSE
UninstallDisplayIcon={app}\{#AppExeName}
OutputDir=Output
OutputBaseFilename=MinecraftVTubing-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[CustomMessages]
english.PerUserInstallFound=An older version of {#AppName} is installed for your user account only.%n%nPlease uninstall it first (Settings > Apps > Installed apps), then run this installer again. Your settings and your skin cache are kept.
french.PerUserInstallFound=Une ancienne version de {#AppName} est installée pour votre compte uniquement.%n%nDésinstallez-la d'abord (Paramètres > Applications > Applications installées), puis relancez cet installeur. Vos réglages et votre cache de skins sont conservés.
english.CameraRegistrationFailed=The virtual camera could not be registered (code %1).%n%nThe application is installed, but the "Minecraft VTubing" camera will not be available. Run the installer again, or report the code to the project.
french.CameraRegistrationFailed=La caméra virtuelle n'a pas pu être enregistrée (code %1).%n%nL'application est installée, mais la caméra "Minecraft VTubing" ne sera pas disponible. Relancez l'installeur ou signalez ce code au projet.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
; Loaded by the Frame Server service: may be locked while a camera is open.
Source: "..\target\release\{#CameraDllName}"; DestDir: "{app}"; Flags: ignoreversion restartreplace uninsrestartdelete
Source: "..\target\release\{#SetupExeName}"; DestDir: "{app}"; Flags: ignoreversion
; ONNX Runtime (body tracking), fetched and verified by the release workflow.
Source: "..\target\release\onnxruntime.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\ONNXRUNTIME-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\ONNXRUNTIME-ThirdPartyNotices.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY-LICENSES.html"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
; Never elevated: started as the user who launched the installer.
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
; Remove the HKLM registration first, then release the DLL (best effort).
Filename: "{app}\{#SetupExeName}"; Parameters: "uninstall"; Flags: runhidden waituntilterminated; RunOnceId: "McvVcamUnregister"
Filename: "{sys}\sc.exe"; Parameters: "stop FrameServer"; Flags: runhidden waituntilterminated; RunOnceId: "McvVcamStopFrameServer"

; Uninstall removes only the installed files and the camera registration.
; User data in %APPDATA%\MinecraftVTubing and %LOCALAPPDATA%\MinecraftVTubing
; is left untouched.

[Code]
function InitializeSetup(): Boolean;
begin
  Result := True;
  { Versions up to 0.2.x were installed per user (uninstall key under HKCU). }
  if RegKeyExists(HKEY_CURRENT_USER, '{#UninstallKey}') then
  begin
    SuppressibleMsgBox(CustomMessage('PerUserInstallFound'), mbError, MB_OK, IDOK);
    Result := False;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  Result := '';
  { Upgrade only: stop the Frame Server so that it releases the previous DLL.
    The service restarts on demand. Errors are ignored (restartreplace covers
    a DLL that stays locked). }
  if FileExists(ExpandConstant('{app}\{#CameraDllName}')) then
    Exec(ExpandConstant('{sys}\sc.exe'), 'stop FrameServer', '', SW_HIDE,
      ewWaitUntilTerminated, ResultCode);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if CurStep = ssPostInstall then
  begin
    { The only step that writes HKLM for the camera. No argument besides the
      fixed verb: every path is derived by the helper from its own location. }
    if not Exec(ExpandConstant('{app}\{#SetupExeName}'), 'install', '', SW_HIDE,
      ewWaitUntilTerminated, ResultCode) then
      ResultCode := -1;
    if ResultCode <> 0 then
      { Keep the opening bracket off the start of a line: Inno Setup reads a
        line that begins with a bracket as a section tag. }
      SuppressibleMsgBox(
        FmtMessage(CustomMessage('CameraRegistrationFailed'), [IntToStr(ResultCode)]),
        mbError, MB_OK, IDOK);
  end;
end;
