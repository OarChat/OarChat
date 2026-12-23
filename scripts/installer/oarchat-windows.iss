; OarChat Windows Native Installer — Quiet Precision v5.0 (Inno Setup 6.7+)
;
; Architectural invariants:
;   1. Per-user zero-UAC default (`PrivilegesRequired=lowest`, `{autopf}\OarChat` -> `%LOCALAPPDATA%\Programs\OarChat`)
;      with full enterprise IT override (`PrivilegesRequiredOverridesAllowed=dialog` / `/ALLUSERS /VERYSILENT`).
;   2. Isolated app payload in `{app}\app\` while Inno Setup's `unins000.exe` / `unins000.dat` stay in `{app}\`.
;      This guarantees `nsh-updater`'s `Installation.root` (`{app}\app`) is byte-for-byte identical to the
;      published `OarChat-{ver}-windows-{arch}.zip`, preserving 100% SHA-256 hits for ~8 MB zstd delta updates.
;   3. Registers `oarchat://` deep-link URL scheme and Windows 10/11 Toast `AppUserModelID`.
;   4. Native Windows 11 Light/Dark switching (`WizardStyle=modern dynamic windows11`) paired with Quiet Precision
;      Retina PNG artwork (`apps\oarchat\assets\installer\windows\wizard-*.png`).

#ifndef AppVersion
  #error "AppVersion must be defined via /DAppVersion=X.Y.Z"
#endif
#ifndef AppNumericVersion
  #define AppNumericVersion "1.0.0.0"
#endif
#ifndef AppArch
  #define AppArch "x86_64"
#endif
#ifndef SourceDir
  #error "SourceDir must be defined via /DSourceDir=path\\to\\OarChat"
#endif
#ifndef RepoRoot
  #error "RepoRoot must be defined via /DRepoRoot=path\\to\\repo"
#endif
#ifndef OutDir
  #define OutDir "."
#endif
#ifndef OutBaseFilename
  #define OutBaseFilename "OarChat-" + AppVersion + "-windows-" + AppArch + "-setup"
#endif

#define AppName "OarChat"
#define AppPublisher "OarChat"
#define AppURL "https://oarchat.com"
#define AppSupportURL "https://oarchat.com/docs/"
#define AppUpdatesURL "https://github.com/OarChat/OarChat/releases"
#define AppExeName "OarChat.exe"
#define AppAUMID "com.omachat.omachatApp"
#define ArtDir RepoRoot + "\apps\oarchat\assets\installer\windows"

[Setup]
; Stable GUID so future upgrades replace in place without duplicating Settings -> Installed apps entries.
AppId={{8F5E3B4A-7C91-4E2A-9B0D-6C21A4E7F108}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppSupportURL}
AppUpdatesURL={#AppUpdatesURL}
VersionInfoVersion={#AppNumericVersion}
VersionInfoCompany={#AppPublisher}
VersionInfoDescription={#AppName} Desktop Setup ({#AppArch})
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}
AppMutex=OarChatDesktopAppMutex

; Zero-UAC per-user install by default (`%LOCALAPPDATA%\Programs\OarChat`), IT `/ALLUSERS` supported.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
UninstallFilesDir={app}
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\app\{#AppExeName}
SetupIconFile={#SourceDir}\nsh\icon.ico

; Native architecture gating (Windows 10 1903+ / Windows 11 x64 & ARM64).
MinVersion=10.0.18362
#if AppArch == "aarch64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif

; Quiet Precision v5.0 — Native Windows 11 Light/Dark dynamic theme & Retina PNG artwork.
WizardStyle=modern dynamic windows11
WizardBackColor=#FFFFFF
WizardBackColorDynamicDark=#131417
WizardImageBackColor=#F4F3EE
WizardImageBackColorDynamicDark=#0D0F14
WizardSmallImageBackColor=#FFFFFF
WizardSmallImageBackColorDynamicDark=#131417
WizardImageFile={#ArtDir}\wizard-side-light.png
WizardImageFileDynamicDark={#ArtDir}\wizard-side-dark.png
WizardSmallImageFile={#ArtDir}\wizard-small-light.png
WizardSmallImageFileDynamicDark={#ArtDir}\wizard-small-dark.png
WizardKeepAspectRatio=yes
WizardImageStretch=yes
WizardResizable=no

; Express flow: skip 1998 Start Menu folder & redundant Ready screens, auto-detect system language.
DisableWelcomePage=no
DisableDirPage=auto
DisableProgramGroupPage=yes
DisableReadyPage=yes
UsePreviousAppDir=yes
UsePreviousTasks=yes
ShowLanguageDialog=auto

; Graceful running-instance closure (Restart Manager).
CloseApplications=yes
CloseApplicationsFilter={#AppExeName}
RestartApplications=no

; High-ratio solid LZMA2 compression (~30% smaller than .zip).
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
OutputDir={#OutDir}
OutputBaseFilename={#OutBaseFilename}

#ifdef SignToolName
SignTool={#SignToolName}
SignedUninstaller=yes
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "chinesesimplified"; MessagesFile: "Languages\ChineseSimplified.isl"

[Messages]
english.WelcomeLabel1=Install OarChat {#AppVersion}
english.WelcomeLabel2=Quiet, native team chat built in 100% Pure Rust (~55 MB RAM).%n%nInstalls for your account with zero administrator prompt, registers oarchat:// links, and enables automatic delta updates.
chinesesimplified.WelcomeLabel1=安装 OarChat {#AppVersion}
chinesesimplified.WelcomeLabel2=安静、极速的 100% 纯 Rust 原生团队协作客户端（约 55 MB 内存）。%n%n默认安装到当前用户目录，无需管理员弹窗，自动注册 oarchat:// 协议与增量静默更新。

[CustomMessages]
english.TaskDesktopIcon=Create a desktop shortcut
english.TaskAutoStart=Launch OarChat on Windows sign-in
english.TaskGroupShortcuts=Shortcuts & startup
english.LaunchAfterInstall=Launch OarChat now
english.UninstallRemoveDataPrompt=Do you also want to remove your local OarChat cache and preferences (%LOCALAPPDATA%\OarChat)?%n%nYour cloud or self-hosted workspace messages will NOT be affected.
chinesesimplified.TaskDesktopIcon=创建桌面快捷方式
chinesesimplified.TaskAutoStart=登录 Windows 时自动启动 OarChat
chinesesimplified.TaskGroupShortcuts=快捷方式与启动项
chinesesimplified.LaunchAfterInstall=完成后立即启动 OarChat
chinesesimplified.UninstallRemoveDataPrompt=是否同时删除本地 OarChat 离线缓存与偏好设置（%LOCALAPPDATA%\OarChat）？%n%n云端及自托管服务器上的聊天记录不会受到任何影响。

[Tasks]
Name: "desktopicon"; Description: "{cm:TaskDesktopIcon}"; GroupDescription: "{cm:TaskGroupShortcuts}"
Name: "autostart"; Description: "{cm:TaskAutoStart}"; GroupDescription: "{cm:TaskGroupShortcuts}"; Flags: unchecked

[Files]
; Isolate the entire packaged OarChat bundle under `{app}\app\` so `{app}\unins000.*`
; never pollutes `nsh-updater`'s delta base SHA-256 tree.
Source: "{#SourceDir}\*"; DestDir: "{app}\app"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\app\{#AppExeName}"; WorkingDir: "{app}\app"; AppUserModelID: "{#AppAUMID}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\app\{#AppExeName}"; WorkingDir: "{app}\app"; AppUserModelID: "{#AppAUMID}"; Tasks: desktopicon

[Registry]
; Register `oarchat://` custom URI scheme (HKA -> HKCU on per-user install, HKLM on /ALLUSERS).
Root: HKA; Subkey: "Software\Classes\oarchat"; ValueType: string; ValueName: ""; ValueData: "URL:OarChat Protocol"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\oarchat"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\oarchat\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\app\{#AppExeName}"",0"
Root: HKA; Subkey: "Software\Classes\oarchat\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\app\{#AppExeName}"" ""%1"""

; Optional launch on Windows sign-in (only when user opts in).
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#AppName}"; ValueData: """{app}\app\{#AppExeName}"""; Tasks: autostart; Flags: uninsdeletevalue

[UninstallDelete]
; Clean up binaries swapped in by future `nsh-updater` in-app updates and any transient staging folders.
Type: filesandordirs; Name: "{app}\app"
Type: filesandordirs; Name: "{app}\.nsh-updater-*"

[Run]
Filename: "{app}\app\{#AppExeName}"; Description: "{cm:LaunchAfterInstall}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  LocalDataDir: String;
begin
  if (CurUninstallStep = usPostUninstall) and (not UninstallSilent) then
  begin
    LocalDataDir := ExpandConstant('{localappdata}\OarChat');
    if DirExists(LocalDataDir) then
    begin
      if MsgBox(CustomMessage('UninstallRemoveDataPrompt'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        DelTree(LocalDataDir, True, True, True);
      end;
    end;
  end;
end;
