; Inno Setup script for LivelyDreams (Windows 10/11 x64)
; Build with: iscc /DAppVersion=1.0.0 packaging\LivelyDreams.iss

#ifndef AppVersion
  #define AppVersion "1.0.1"
#endif

#define AppName "LivelyDreams"
#define AppPublisher "Jinsu J"
#define AppWebsite "https://jinsu-2005.github.io/LivelyDreams"
#define AppURL "https://github.com/jinsu-2005/LivelyDreams"
#define AppExeName "LivelyDreams.exe"
#define EngineExeName "LivelyDreamsEngine.exe"
#define WebHelperExeName "LivelyDreamsWebHelper.exe"

[Setup]
AppId={{8E74F2B1-92A6-4F91-B5C8-39D1E621A40F}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppWebsite}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases
LicenseFile=..\LICENSE
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
AllowNoIcons=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\release
OutputBaseFilename=LivelyDreams-{#AppVersion}-Windows-x64-Setup
SetupIconFile=..\assets\icons\app.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
DisableProgramGroupPage=yes
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "autostart"; Description: "Start LivelyDreams Background Engine automatically with Windows"; GroupDescription: "Startup:"

[Files]
Source: "..\target\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\{#EngineExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\{#WebHelperExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\icons\app.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\bundled-wallpapers\*"; DestDir: "{app}\bundled-wallpapers"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "LivelyDreamsEngine"; ValueData: """{app}\{#EngineExeName}"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[Code]
procedure StopRunningEngine();
var
  ResultCode: Integer;
begin
  Exec('taskkill.exe', '/F /IM LivelyDreams.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec('taskkill.exe', '/F /IM LivelyDreamsEngine.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec('taskkill.exe', '/F /IM LivelyDreamsWebHelper.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningEngine();
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    StopRunningEngine();
  end;
end;
