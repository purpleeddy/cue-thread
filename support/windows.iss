[Setup]
AppId=com.cuethread.windows
SetupMutex=Local\com.cuethread.windows.setup
AppName=CueThread
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}.0
DefaultDirName={localappdata}\Programs\CueThread
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
WizardStyle=modern
SetupIconFile=CueThread.ico
UninstallDisplayIcon={app}\CueThread.ico
OutputDir=..\dist
OutputBaseFilename=CueThread-windows-x64-Setup
Compression=lzma2/normal
SolidCompression=yes
ShowLanguageDialog=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"

[Messages]
ko.FinishedLabel=CueThread 설치가 끝났습니다.%n%n처음 사용한다면 ‘새 번역’에서 ‘추천 구성 설치’를 선택하세요. 모델을 내려받을 때는 인터넷 연결이 필요합니다.
en.FinishedLabel=CueThread is installed.%n%nOn first use, open New translation to download the recommended models. You need an internet connection for the download.

[CustomMessages]
ko.RetryStandard=설치 프로그램을 닫고 일반 권한으로 다시 열어 주세요.
ko.RemovePrevious=Windows 설정의 설치된 앱에서 CueThread %1을 삭제한 뒤 다시 설치해 주세요.
ko.ClosePrevious=실행 중인 CueThread를 종료한 뒤 다시 시도해 주세요.
ko.RemoveFailed=CueThread %1을 제거하지 못했습니다. Windows 설정에서 설치 상태를 확인한 뒤 다시 시도해 주세요.
en.RetryStandard=Close Setup and reopen it without administrator privileges.
en.RemovePrevious=Uninstall CueThread %1 from Installed apps in Windows Settings and try again.
en.ClosePrevious=Close CueThread and its workers, then retry the upgrade.
en.RemoveFailed=Could not remove CueThread %1. Check the installation in Windows Settings and try again.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#AppSource}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\CueThread"; Filename: "{app}\CueThread.exe"; IconFilename: "{app}\CueThread.ico"
Name: "{userdesktop}\CueThread"; Filename: "{app}\CueThread.exe"; IconFilename: "{app}\CueThread.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\CueThread.exe"; Description: "{cm:LaunchProgram,CueThread}"; Flags: nowait postinstall skipifsilent

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\com.cuethread.windows_is1';

function OpenForWrite(Path: String; Access, Share, Security, Creation, Flags, Template: Cardinal): Integer;
  external 'CreateFileW@kernel32.dll stdcall';
function CloseFileHandle(Handle: Integer): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function InUse(Path: String): Boolean;
var
  Handle: Integer;
begin
  { GENERIC_WRITE, no sharing, OPEN_EXISTING. Never modify the file. }
  Handle := OpenForWrite(Path, $40000000, 0, 0, 3, 0, 0);
  Result := Handle = -1;
  if not Result then CloseFileHandle(Handle);
end;

function PlainDirectory(Path: String): Boolean;
var
  Entry: TFindRec;
begin
  Result := False;
  if not FindFirst(Path, Entry) then Exit;
  try
    Result := (Entry.Attributes and $410) = $10; { directory, no reparse point }
  finally
    FindClose(Entry);
  end;
end;

function PlainTree(Path: String): Boolean;
var
  Entry: TFindRec;
begin
  Result := False;
  if not PlainDirectory(Path) then Exit;
  if not FindFirst(Path + '\*', Entry) then Exit;
  try
    repeat
      if (Entry.Name <> '.') and (Entry.Name <> '..') then begin
        if (Entry.Attributes and $400) <> 0 then Exit;
        if (Entry.Attributes and $10) <> 0 then
          if not PlainTree(Path + '\' + Entry.Name) then Exit;
      end;
    until not FindNext(Entry);
    Result := True;
  finally
    FindClose(Entry);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  App, Version, Location, Registered, Uninstaller, Worker, Interpreter, Server: String;
  Status, Attempt: Integer;
begin
  Result := '';
  App := ExpandConstant('{app}');
  if not RegQueryStringValue(HKCU, UninstallKey, 'DisplayVersion', Version) then Exit;
  if (Version <> '0.1.0') and (Version <> '0.1.1') then Exit;
  { Per-user files must never be executed with elevated privileges. }
  Result := CustomMessage('RetryStandard');
  if IsAdmin then Exit;
  Result := FmtMessage(CustomMessage('RemovePrevious'), [Version]);
  if not RegQueryStringValue(HKCU, UninstallKey, 'InstallLocation', Location) then Exit;
  if CompareText(AddBackslash(Location), AddBackslash(App)) <> 0 then Exit;

  { The old Inno log is the only inventory of installed files. Never delete
    runtime directories wholesale or execute a command read from the registry. }
  Uninstaller := App + '\unins000.exe';
  Worker := App + '\resources\model_worker.py';
  Interpreter := App + '\resources\runtime\python.exe';
  Server := App + '\resources\llama-server.exe';
  if CompareText(App, ExpandConstant('{localappdata}\Programs\CueThread')) <> 0 then Exit;
  if not RegQueryStringValue(HKCU, UninstallKey, 'UninstallString', Registered) then Exit;
  if CompareText(RemoveQuotes(Registered), Uninstaller) <> 0 then Exit;
  if not PlainDirectory(ExtractFileDir(App)) then Exit;
  if not PlainTree(App) then Exit;
  if not FileExists(Uninstaller) or not FileExists(App + '\unins000.dat') or
     not FileExists(Worker) or not FileExists(Interpreter) or
     not FileExists(Server) or not FileExists(App + '\CueThread.exe') then Exit;

  Result := CustomMessage('ClosePrevious');
  if InUse(App + '\CueThread.exe') or InUse(Interpreter) or InUse(Server) then Exit;
  Result := FmtMessage(CustomMessage('RemoveFailed'), [Version]);
  if not ExecAsOriginalUser(Uninstaller, '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART',
      ExpandConstant('{tmp}'), SW_HIDE, ewWaitUntilTerminated, Status) then Exit;
  if Status <> 0 then Exit;
  { The temporary copy of Inno's uninstaller can outlive the original. }
  for Attempt := 1 to 300 do begin
    if not FileExists(Uninstaller) and not FileExists(App + '\unins000.dat') then Break;
    Sleep(100);
  end;
  if FileExists(Worker) or FileExists(Interpreter) or FileExists(Server) or
     FileExists(Uninstaller) or FileExists(App + '\unins000.dat') then Exit;
  Result := '';
end;
