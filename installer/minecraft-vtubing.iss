; Minecraft VTubing - Inno Setup 6 script.
; Developed by AzurHOSTS (https://azurhosts.com), powered by AzurWare.fr.
; Build: iscc /DAppVersion=0.1.0 installer\minecraft-vtubing.iss
; Paths are relative to this script.

#ifndef AppVersion
  #error AppVersion is required: iscc /DAppVersion=x.y.z minecraft-vtubing.iss
#endif

#define AppName "Minecraft VTubing"
#define AppExeName "minecraft-vtubing.exe"

[Setup]
AppId={{7E354790-48EE-444F-9AFC-3BA8FA14D00A}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=AzurHOSTS
AppPublisherURL=https://azurhosts.com
AppSupportURL=https://github.com/IzoukuSenpai/minecraft-vtubing
VersionInfoVersion={#AppVersion}
; Per-user install, no elevation and no elevation prompt.
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; Windows 11, 64-bit only.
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

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY-LICENSES.html"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

; Uninstall removes only the installed files. User data in
; %APPDATA%\MinecraftVTubing and %LOCALAPPDATA%\MinecraftVTubing is left untouched.
