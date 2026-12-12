; Hotkey Translator -- Inno Setup 6 installer script
; Per-user installation: no administrator rights / no UAC elevation required.

#define AppName "Hotkey Translator"
#define AppVersion "0.1.0"
#define AppExeName "hotkey-translator.exe"

[Setup]
AppId={{DB4269F4-957B-4C6B-A2FF-3DCF419E159F}
AppName={#AppName}
AppVersion={#AppVersion}
VersionInfoVersion=0.1.0.0
AppVerName={#AppName} {#AppVersion}
AppPublisher=Hotkey Translator
AppPublisherURL=
AppSupportURL=
AppUpdatesURL=
; Per-user install (lowest privileges): no admin / no UAC.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\HotkeyTranslator
DisableProgramGroupPage=yes
DefaultGroupName=Hotkey Translator
; Output to installer\Output (relative to this script).
OutputDir=Output
OutputBaseFilename=HotkeyTranslator-Setup
Compression=lzma
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\icon.ico
UninstallDisplayName=Hotkey Translator
; Graceful shutdown of a running instance is handled in [Code]
; ({app}\hotkey-translator.exe --quit), so let Inno's Restart Manager
; / CloseApplications feature stay out of the way.
CloseApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "ukrainian"; MessagesFile: "compiler:Languages\Ukrainian.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
#ifndef SkipFiles
; release binary built by `cargo build --release`
Source: "..\target\release\hotkey-translator.exe"; DestDir: "{app}"; DestName: "hotkey-translator.exe"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}"; DestName: "icon.ico"; Flags: ignoreversion
#endif

[Icons]
Name: "{group}\Hotkey Translator"; Filename: "{app}\hotkey-translator.exe"; IconFilename: "{app}\icon.ico"; WorkingDir: "{app}"; Comment: "Hotkey Translator"
Name: "{userdesktop}\Hotkey Translator"; Filename: "{app}\hotkey-translator.exe"; IconFilename: "{app}\icon.ico"; WorkingDir: "{app}"; Comment: "Hotkey Translator"; Tasks: desktopicon

[Run]
; "Run Hotkey Translator after install" checkbox on the finished page.
Filename: "{app}\hotkey-translator.exe"; Description: "{cm:LaunchProgram,Hotkey Translator}"; Flags: nowait postinstall skipifsilent

[Code]
function IsAppRunning: Boolean;
var
  ResultCode: Integer;
  TempPath: string;
  Output: AnsiString;
begin
  Result := False;
  TempPath := ExpandConstant('{tmp}\hotkey-translator-tasklist.txt');
  DeleteFile(TempPath);
  if Exec(ExpandConstant('{sys}\cmd.exe'),
          '/c tasklist /FI "IMAGENAME eq hotkey-translator.exe" > "' + TempPath + '" 2>&1',
          '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    if LoadStringFromFile(TempPath, Output) then
      Result := Pos('hotkey-translator.exe', Output) > 0;
  end;
  DeleteFile(TempPath);
end;

procedure StopRunningApp;
var
  AppPath: string;
  ResultCode: Integer;
  I: Integer;
begin
  AppPath := ExpandConstant('{app}\hotkey-translator.exe');
  { Gracefully ask the running instance to exit (the app implements
    --quit by signalling the running instance, then exits itself). }
  if FileExists(AppPath) then
    Exec(AppPath, '--quit', '', SW_HIDE, ewNoWait, ResultCode);

  { Wait up to ~5 seconds for the running instance to exit
    (bounded loop: 20 x Sleep(250) = 5000 ms). }
  for I := 1 to 20 do
  begin
    Sleep(250);
    if not IsAppRunning then
      Exit;
  end;

  { Only force-terminate if the app is still running. }
  if IsAppRunning then
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM hotkey-translator.exe',
         '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  { Before install (e.g. upgrade): stop the running instance first so
    the exe can be replaced. }
  if CurStep = ssInstall then
    StopRunningApp;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  { Before uninstall: gracefully stop the running instance first. }
  if CurUninstallStep = usUninstall then
    StopRunningApp
  else if CurUninstallStep = usPostUninstall then
  begin
    { Remove autostart registration... }
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'HotkeyTranslator');
    { ...but deliberately PRESERVE the user's data: do NOT delete
      %APPDATA%\HotkeyTranslator (settings JSON) and do NOT delete
      the Credential Manager secret used to store the API key.
      Inno Setup only removes the files it installed (in the app folder),
      which is exactly the desired behaviour here. }
  end;
end;
