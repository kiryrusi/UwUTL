#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

[Setup]
AppId={{CE9D22DA-278A-4479-848F-00038A870522}
AppName=UwU
AppVersion={#AppVersion}
AppPublisher=kiryrusi
DefaultDirName={localappdata}\Programs\UwU
DefaultGroupName=UwU
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=UwU-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\wordbubble-ai.exe
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional icons:"; Flags: unchecked

[Files]
Source: "..\target\release\wordbubble-ai.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\onnxruntime-1.24.2\onnxruntime-win-x64-1.24.2\lib\onnxruntime.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\onnxruntime-1.24.2\onnxruntime-win-x64-1.24.2\lib\onnxruntime_providers_shared.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-APACHE-2.0.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\RAPIDOCR-NOTICE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\onnxruntime-1.24.2\onnxruntime-win-x64-1.24.2\LICENSE"; DestDir: "{app}"; DestName: "LICENSE-ONNXRUNTIME.txt"; Flags: ignoreversion
Source: "..\target\onnxruntime-1.24.2\onnxruntime-win-x64-1.24.2\ThirdPartyNotices.txt"; DestDir: "{app}"; DestName: "THIRD-PARTY-NOTICES-ONNXRUNTIME.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\UwU"; Filename: "{app}\wordbubble-ai.exe"
Name: "{autodesktop}\UwU"; Filename: "{app}\wordbubble-ai.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\wordbubble-ai.exe"; Description: "Launch UwU"; Flags: postinstall nowait skipifsilent unchecked

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

function RemoveStartupValue(const ValueName: String): Boolean;
begin
  if not RegValueExists(HKCU, RunKey, ValueName) then
    Result := True
  else
    Result := RegDeleteValue(HKCU, RunKey, ValueName);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then begin
    if not RemoveStartupValue('UwU') or
      not RemoveStartupValue('WordBubble AI') then
      MsgBox('UwU could not remove its Windows startup entry.', mbError, MB_OK);
  end;
end;
