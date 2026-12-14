#define AppVersion "0.6.2"

[Setup]
AppId={{74C299A7-7C09-4416-A633-9CEF9EED5F71}
AppName=QuickFrame
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
AppPublisher=CalamityTheWatcher
AppPublisherURL=https://github.com/CalamityTheWatcher/QuickFrame
DefaultDirName={localappdata}\Programs\QuickFrame
DefaultGroupName=QuickFrame
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
MinVersion=10.0.22000
ArchitecturesAllowed=x64compatible
AppMutex=Local\QuickFrame.Tray
UninstallDisplayIcon={app}\QuickFrame.exe
OutputDir=..\dist
OutputBaseFilename=QuickFrame-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes

[Files]
Source: "..\target\release\quickframe.exe"; DestDir: "{tmp}"; DestName: "QuickFrameValidation.exe"; Flags: dontcopy
Source: "..\target\release\quickframe.exe"; DestDir: "{app}"; DestName: "QuickFrame.exe"; Flags: ignoreversion
Source: "..\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Tasks]
Name: "startup"; Description: "Start QuickFrame when I sign in"; GroupDescription: "Windows integration"
Name: "printscreen"; Description: "Use QuickFrame for the Windows Print Screen shortcut"; GroupDescription: "Windows integration"

[Icons]
Name: "{group}\QuickFrame"; Filename: "{app}\QuickFrame.exe"; Parameters: "{code:AppArguments}"; WorkingDir: "{app}"

[Registry]
Root: HKCU; Subkey: "Software\QuickFrame\Installer"; ValueType: string; ValueName: "Hotkey"; ValueData: "{code:SavedHotkey}"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "QuickFrame"; ValueData: "{code:StartupCommand}"; Tasks: startup; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "QuickFrame"; Tasks: not startup; Flags: deletevalue

[Run]
Filename: "{app}\QuickFrame.exe"; Parameters: "{code:AppArguments}"; WorkingDir: "{app}"; Description: "Start QuickFrame"; Flags: postinstall nowait skipifsilent

[Code]
const
  InstallerKey = 'Software\QuickFrame\Installer';
  KeyboardKey = 'Control Panel\Keyboard';
  PrintScreenValue = 'PrintScreenKeyForSnippingEnabled';
  BackupState = 'PrintScreenBackup';
  BackupValue = 'PreviousPrintScreenValue';

var
  ShortcutPage: TInputQueryWizardPage;
  ValidatorExtracted: Boolean;

function SendMessageTimeout(Wnd: HWND; Msg: UINT; WParam: DWORD;
  Area: String; Flags: UINT; Timeout: UINT; var Reply: DWORD): Integer;
  external 'SendMessageTimeoutW@user32.dll stdcall';

procedure InitializeWizard;
var
  Previous: String;
begin
  if not RegQueryStringValue(HKCU, InstallerKey, 'Hotkey', Previous) then
    Previous := 'PrintScreen';
  ShortcutPage := CreateInputQueryPage(wpSelectDir, 'Capture shortcut',
    'Choose the shortcut that opens QuickFrame.',
    'Enter Numpad2, PrintScreen, or a combination such as Ctrl+Shift+F9. ' +
    'The next page controls startup and the Windows Print Screen binding.');
  ShortcutPage.Add('Shortcut', False);
  ShortcutPage.Values[0] := ExpandConstant('{param:HOTKEY|' + Previous + '}');
end;

function SavedHotkey(Param: String): String;
begin
  Result := Trim(ShortcutPage.Values[0]);
end;

function AppArguments(Param: String): String;
begin
  Result := '--hotkey "' + SavedHotkey('') + '"';
  if WizardIsTaskSelected('printscreen') then
    Result := Result + ' --also-print-screen';
end;

function StartupCommand(Param: String): String;
begin
  Result := '"' + ExpandConstant('{app}\QuickFrame.exe') + '" ' + AppArguments('');
end;

function NeedsPrintScreenOption: Boolean;
var
  Key: String;
begin
  Key := Uppercase(SavedHotkey(''));
  Result := ((Key = 'PRINTSCREEN') or (Key = 'PRTSC') or (Key = 'PRTSCN')) and
    not WizardIsTaskSelected('printscreen');
end;

function ValidateHotkey: String;
var
  Key: String;
  ExitCode: Integer;
begin
  Result := 'Enter Numpad2, PrintScreen, or a shortcut such as Ctrl+Shift+F9. Windows reserves F12.';
  Key := SavedHotkey('');
  if (Key = '') or (Length(Key) > 64) or (Pos('"', Key) > 0) then
    Exit;
  if not ValidatorExtracted then begin
    ExtractTemporaryFile('QuickFrameValidation.exe');
    ValidatorExtracted := True;
  end;
  if Exec(ExpandConstant('{tmp}\QuickFrameValidation.exe'), '--validate-hotkey "' + Key + '"',
      '', SW_HIDE, ewWaitUntilTerminated, ExitCode) and (ExitCode = 0) then
    Result := '';
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Problem: String;
begin
  Problem := '';
  if CurPageID = ShortcutPage.ID then
    Problem := ValidateHotkey
  else if (CurPageID = wpSelectTasks) and NeedsPrintScreenOption then
    Problem := 'Select the Print Screen option or go back and choose a different shortcut.';
  Result := Problem = '';
  if not Result then
    SuppressibleMsgBox(Problem, mbError, MB_OK, IDOK);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := ValidateHotkey;
  if (Result = '') and NeedsPrintScreenOption then
    Result := 'Select the Print Screen option or choose a different shortcut.';
end;

procedure NotifyKeyboardSettings;
var
  Reply: DWORD;
begin
  Reply := 0;
  SendMessageTimeout($FFFF, $001A, 0, KeyboardKey, $0002, 100, Reply);
end;

procedure TakeOverPrintScreen;
var
  Previous: Cardinal;
  State: String;
begin
  if not RegQueryStringValue(HKCU, InstallerKey, BackupState, State) then begin
    if RegQueryDWordValue(HKCU, KeyboardKey, PrintScreenValue, Previous) then begin
      if not RegWriteDWordValue(HKCU, InstallerKey, BackupValue, Previous) then
        RaiseException('Could not back up the Windows Print Screen preference.');
      State := 'value';
    end else begin
      if RegValueExists(HKCU, KeyboardKey, PrintScreenValue) then
        RaiseException('Windows has an unexpected Print Screen preference.');
      State := 'missing';
    end;
    if not RegWriteStringValue(HKCU, InstallerKey, BackupState, State) then
      RaiseException('Could not back up the Windows Print Screen preference.');
  end;
  if not RegWriteDWordValue(HKCU, KeyboardKey, PrintScreenValue, 0) then
    RaiseException('Could not turn off the Windows Print Screen shortcut.');
  NotifyKeyboardSettings;
end;

procedure RestorePrintScreen;
var
  State: String;
  Current, Previous: Cardinal;
  Restored: Boolean;
begin
  if not RegQueryStringValue(HKCU, InstallerKey, BackupState, State) then
    Exit;
  if RegQueryDWordValue(HKCU, KeyboardKey, PrintScreenValue, Current) and (Current = 0) then begin
    Restored := False;
    if State = 'missing' then
      Restored := RegDeleteValue(HKCU, KeyboardKey, PrintScreenValue)
    else if (State = 'value') and RegQueryDWordValue(HKCU, InstallerKey, BackupValue, Previous) then
      Restored := RegWriteDWordValue(HKCU, KeyboardKey, PrintScreenValue, Previous);
    if not Restored then
      RaiseException('Could not restore the Windows Print Screen preference.');
    NotifyKeyboardSettings;
  end;
  RegDeleteValue(HKCU, InstallerKey, BackupValue);
  RegDeleteValue(HKCU, InstallerKey, BackupState);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then begin
    if WizardIsTaskSelected('printscreen') then
      TakeOverPrintScreen
    else
      RestorePrintScreen;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RestorePrintScreen;
end;
