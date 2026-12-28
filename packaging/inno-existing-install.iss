; Detects a MyTunes that is already installed and offers to uninstall it first,
; to install in another folder, or to cancel. From marklens-ports, without the
; parts for its older NSIS installers. A silent installation replaces it.

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#SetupSetting("AppId")}_is1';

function ExistingInstall(const ValueName: String): String;
begin
  Result := '';
  if not RegQueryStringValue(HKLM, UninstallKey, ValueName, Result) then
    RegQueryStringValue(HKCU, UninstallKey, ValueName, Result);
end;

function RunUninstaller(const Uninstaller: String): Boolean;
var
  ResultCode: Integer;
  Problem: String;
begin
  Problem := '';
  if not Exec(Uninstaller, '/SILENT /NORESTART /SUPPRESSMSGBOXES', '', SW_SHOW, ewWaitUntilTerminated, ResultCode) then
    Problem := SysErrorMessage(ResultCode)
  else if ResultCode <> 0 then
    Problem := 'It returned error ' + IntToStr(ResultCode) + '.';
  Result := Problem = '';
  if not Result then
    SuppressibleMsgBox('The existing {#MyAppName} could not be uninstalled:' + #13#10 + Problem + #13#10#13#10 +
      'Uninstall it in Windows Settings, then run this installer again.', mbError, MB_OK, IDOK);
end;

function InitializeSetup(): Boolean;
var
  Uninstaller, Msg: String;
begin
  Result := True;
  Uninstaller := RemoveQuotes(ExistingInstall('UninstallString'));
  if (Uninstaller = '') or not FileExists(Uninstaller) then
    Exit;

  Msg := '{#MyAppName} ' + ExistingInstall('DisplayVersion') + ' is already installed at:' + #13#10 +
    ExistingInstall('InstallLocation') + #13#10#13#10 +
    'Yes    - Uninstall it, then install {#MyAppVersion}. Your settings and library are kept.' + #13#10 +
    'No     - Install {#MyAppVersion} in another folder, and leave it where it is.' + #13#10 +
    'Cancel - Do not install.';
  case SuppressibleMsgBox(Msg, mbConfirmation, MB_YESNOCANCEL, IDYES) of
    IDYES: Result := RunUninstaller(Uninstaller);
    IDCANCEL: Result := False;
  end;
end;

// The chosen folder may hold an installation that Windows no longer lists.
function NextButtonClick(CurPageID: Integer): Boolean;
var
  Uninstaller: String;
begin
  Result := True;
  if CurPageID <> wpSelectDir then
    Exit;
  Uninstaller := AddBackslash(WizardDirValue) + 'unins000.exe';
  if not FileExists(Uninstaller) then
    Exit;
  case SuppressibleMsgBox('There is already an installed program in:' + #13#10 + WizardDirValue + #13#10#13#10 +
      'Yes    - Uninstall it, then install {#MyAppVersion}.' + #13#10 +
      'No     - Install {#MyAppVersion} over it.' + #13#10 +
      'Cancel - Choose another folder.', mbConfirmation, MB_YESNOCANCEL, IDNO) of
    IDYES: Result := RunUninstaller(Uninstaller);
    IDCANCEL: Result := False;
  end;
end;
