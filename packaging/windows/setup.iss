; The Windows setup file. scripts\setup.ps1 compiles it:
;   ISCC /DVersion=1.2.3 /DSource=<folder with TMPlayer.exe and natives> /O<out> setup.iss
;
; For one user and without an administrator: TMPlayer replaces its own files when it updates
; itself, so they have to be where that user may write.
#ifndef Version
  #error Version is not set: run scripts\setup.ps1
#endif

; Never change this: it is how Windows knows a later version, and what src\os\windows.rs looks for.
#define Id "7B0D2C57-5A0E-4C0B-9B1E-2F6C41D7A3E8"
; What src\os\windows.rs holds while TMPlayer is open.
#define Mutex "TMPlayer-rs-is-open"

[Setup]
AppId={{{#Id}}
AppName=TMPlayer
AppVersion={#Version}
AppVerName=TMPlayer {#Version}
AppPublisher=TMPlayer
AppPublisherURL=https://tmplayer.org
AppSupportURL=https://github.com/JittoJoseph/tmplayer-rs/issues
AppUpdatesURL=https://github.com/JittoJoseph/tmplayer-rs/releases
AppComments=Plays the videos in your own Telegram chats
AppCopyright=TMPlayer contributors, GPL 3
VersionInfoVersion={#Version}
VersionInfoProductName=TMPlayer
VersionInfoDescription=TMPlayer Setup

PrivilegesRequired=lowest
DefaultDirName={autopf}\TMPlayer
DisableProgramGroupPage=yes
DisableReadyPage=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0

; An open TMPlayer is asked to close, and ends as if its window had been closed.
CloseApplications=yes
RestartApplications=no

OutputBaseFilename=TMPlayer-{#Version}-windows-x64-setup
SetupIconFile=..\..\assets\tmplayer.ico
UninstallDisplayIcon={app}\TMPlayer.exe
UninstallDisplayName=TMPlayer
WizardStyle=modern dynamic
WizardImageFile=wizard.png
WizardSmallImageFile=wizard-small.png
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; A version that waits to go in, or one that was taken back, must not undo this one.
Type: filesandordirs; Name: "{app}\.update"
Type: filesandordirs; Name: "{app}\natives"

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\TMPlayer"; Filename: "{app}\TMPlayer.exe"; WorkingDir: "{app}"; Comment: "Plays the videos in your own Telegram chats"
Name: "{autodesktop}\TMPlayer"; Filename: "{app}\TMPlayer.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\TMPlayer.exe"; Description: "{cm:LaunchProgram,TMPlayer}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; What later versions brought with them.
Type: filesandordirs; Name: "{app}\.update"
Type: filesandordirs; Name: "{app}\natives"
Type: files; Name: "{app}\TMPlayer.exe"
Type: dirifempty; Name: "{app}"

[Code]
function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and CheckForMutexes('{#Mutex}') do
    Result := SuppressibleMsgBox('TMPlayer is open. Close it, then press OK to go on.', mbError, MB_OKCANCEL, IDCANCEL) = IDOK;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Data: String;
begin
  Data := ExpandConstant('{localappdata}\TMPlayer-rs');
  if (Step = usPostUninstall) and DirExists(Data) then
    if SuppressibleMsgBox('Remove your sign in, history, settings and streamed videos as well?' + #13#10#13#10 +
      'Videos you saved to a folder of your own stay. Choose No if you want to install TMPlayer again.',
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      DelTree(Data, True, True, True);
end;
