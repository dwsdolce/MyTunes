; Inno Setup script for MyTunes. Normally built by packaging\build_win.bat (cmd)
; or packaging/build_win (Git Bash, Cygwin), which build the program and write
; the version to build\installer_version first. It comes from a file because Git
; Bash garbles /D arguments.

#define VersionFile AddBackslash(SourcePath) + "..\build\installer_version"
#if !FileExists(VersionFile)
  #error build\installer_version is missing. Run packaging\build_win.bat instead.
#endif
#define VersionHandle FileOpen(VersionFile)
#define MyAppVersion Trim(FileRead(VersionHandle))
#expr FileClose(VersionHandle)

#define MyAppName "MyTunes"
#define MyAppPublisher "Dolce Sfogato"
#define MyAppURL "https://github.com/dwsdolce/MyTunes"
#define MyAppExeName "mytunes.exe"

[Setup]
; Identifies MyTunes to Windows. Never change it: upgrades would stop replacing
; older versions.
AppId={{C079B6BB-0764-429A-A3C4-5D27FEDE53F6}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultDirName={autopf}\{#MyAppName}
DisableProgramGroupPage=yes
; Always show the folder page, so another folder can be chosen when there is
; already a version installed (see inno-existing-install.iss).
UsePreviousAppDir=no
DisableDirPage=no
; For everyone by default; the first dialog also offers "only for me", which
; needs no administrator rights.
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\installer
OutputBaseFilename=MyTunes_V{#MyAppVersion}
SetupIconFile=..\crates\app\icons\icon.ico
Compression=lzma2/max
SolidCompression=yes
UninstallDisplayIcon={app}\{#MyAppExeName}
VersionInfoVersion={#MyAppVersion}
VersionInfoProductVersion={#MyAppVersion}
VersionInfoProductName={#MyAppName}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Setup
VersionInfoCopyright=Copyright (C) 2026 David Smith
WizardStyle=modern
; Asks a running MyTunes to close, instead of needing a restart.
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
; A separate file, as its licence asks: it can be replaced by another build.
Source: "..\vendor\mpv\libmpv-2.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\NOTICES.md"; DestDir: "{app}\licenses"; DestName: "NOTICES.txt"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}\licenses"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "licenses\*.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent

; Must come before this script's own [Code] section.
#include "inno-existing-install.iss"

[Code]
// The window is drawn by the WebView2 runtime. Windows 11 has it, and Windows
// 10 got it with Edge, so downloading it is only for old computers. "0.0.0.0"
// means that Windows knows of it but it isn't installed.
const
  WebView2Key = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  WebView2Url = 'https://go.microsoft.com/fwlink/p/?LinkId=2124703';

function HasVersion(const RootKey: Integer; const SubKey: String): Boolean;
var
  Version: String;
begin
  Result := RegQueryStringValue(RootKey, SubKey, 'pv', Version) and (Version <> '') and (Version <> '0.0.0.0');
end;

function WebView2Installed(): Boolean;
begin
  Result := HasVersion(HKLM, 'SOFTWARE\WOW6432Node\' + WebView2Key) or
            HasVersion(HKLM, 'SOFTWARE\' + WebView2Key) or
            HasVersion(HKCU, 'Software\' + WebView2Key);
end;

// If this fails, MyTunes is still installed: the runtime can be added later.
procedure CurStepChanged(CurStep: TSetupStep);
var
  Problem: String;
  ResultCode: Integer;
begin
  if (CurStep <> ssInstall) or WebView2Installed() then
    Exit;
  Problem := '';
  try
    DownloadTemporaryFile(WebView2Url, 'MicrosoftEdgeWebview2Setup.exe', '', nil);
    if not Exec(ExpandConstant('{tmp}\MicrosoftEdgeWebview2Setup.exe'), '/silent /install', '',
                SW_SHOW, ewWaitUntilTerminated, ResultCode) then
      Problem := SysErrorMessage(ResultCode)
    else if ResultCode <> 0 then
      Problem := 'Its installer returned error ' + IntToStr(ResultCode) + '.';
  except
    Problem := GetExceptionMessage;
  end;
  if Problem <> '' then
    SuppressibleMsgBox('MyTunes needs the Microsoft WebView2 runtime, which could not be installed:' + #13#10 +
      Problem + #13#10#13#10 +
      'Install it from https://developer.microsoft.com/microsoft-edge/webview2/ before starting MyTunes.',
      mbError, MB_OK, IDOK);
end;
