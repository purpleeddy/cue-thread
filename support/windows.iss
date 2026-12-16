[Setup]
AppId=com.cuethread.windows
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
ko.FinishedLabel=CueThread 설치가 끝났습니다.%n%n처음 사용한다면 ‘새 번역’에서 ‘추천 모델 설치’를 선택하세요. 모델을 내려받을 때는 인터넷 연결이 필요합니다.
en.FinishedLabel=CueThread is installed.%n%nOn first use, open New translation to download the recommended models. You need an internet connection for the download.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\dist\CueThread\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\CueThread"; Filename: "{app}\CueThread.exe"; IconFilename: "{app}\CueThread.ico"
Name: "{userdesktop}\CueThread"; Filename: "{app}\CueThread.exe"; IconFilename: "{app}\CueThread.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\CueThread.exe"; Description: "{cm:LaunchProgram,CueThread}"; Flags: nowait postinstall skipifsilent
