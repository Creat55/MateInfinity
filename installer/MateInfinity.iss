; =====================================================================
;  installer/MateInfinity.iss
;  ---------------------------------------------------------------------
;  Mate∞ (MateInfinity) Inno Setup 6 安装包脚本
;  由 `cargo xtask package` 自动调用 ISCC.exe 编译生成：
;    dist/MateInfinity-v{version}-windows-x64-setup.exe
;
;  由 xtask 传入的预处理器宏：
;    /DAppVersion=1.0.3
;    /DStageDir=H:\work\MateX\dist\MateInfinity-v1.0.3-windows-x64
;    /DOutputDir=H:\work\MateX\dist
;    /DOutputBaseFilename=MateInfinity-v1.0.3-windows-x64-setup
;    /DIconPath=H:\work\MateX\app\icons\icon.ico
; =====================================================================

#ifndef AppVersion
  #define AppVersion "1.0.3"
#endif
#ifndef StageDir
  #define StageDir "..\dist\MateInfinity-v" + AppVersion + "-windows-x64"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif
#ifndef OutputBaseFilename
  #define OutputBaseFilename "MateInfinity-v" + AppVersion + "-windows-x64-setup"
#endif
#ifndef IconPath
  #define IconPath "..\app\icons\icon.ico"
#endif

#define AppName "Mate∞"
#define AppDisplayName "Mate∞ (MateInfinity)"
#define AppPublisher "Creat.wu"
#define AppURL "https://github.com/Creat55/MateInfinity"
#define AppExeName "MateInfinity.exe"
#define SettingsExeName "MateInfinitySettings.exe"

[Setup]
; 固定 AppId：后续升级版本自动覆盖安装，不重复生成卸载项
AppId={{7B6E3A5C-4D92-4E81-A31B-9C4D6F28A1E5}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppDisplayName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases

; 仅支持 64 位 Windows 10 / 11
MinVersion=10.0
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

; 默认当前用户免 UAC 安装到 %LOCALAPPDATA%\Programs\MateInfinity，也允许在向导中选择为所有用户安装
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
DefaultDirName={autopf}\MateInfinity
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes

; 现代高 DPI 向导样式（支持系统浅色/深色自动适配）
WizardStyle=modern dynamic
SetupIconFile={#IconPath}
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppDisplayName}

; 升级/卸载时自动检测并提示关闭运行中的实例（兼容旧版 Mate8 互斥体）
AppMutex=Local\MateInfinity.SingleInstance,Local\Mate8.SingleInstance
CloseApplications=yes
CloseApplicationsFilter=*.exe,*.dll
RestartApplications=no

; LZMA2 固实高压缩，安装包体积更小
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}

; 自动匹配系统语言（中文系统自动显示简体中文，其余默认英文）
ShowLanguageDialog=auto
UsePreviousLanguage=yes

; 安装包 exe 文件版本信息
VersionInfoVersion={#AppVersion}.0
VersionInfoProductName=MateInfinity
VersionInfoCompany={#AppPublisher}
VersionInfoDescription=Mate∞ (MateInfinity) Setup

[Languages]
Name: "chinesesimplified"; MessagesFile: "ChineseSimplified.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
chinesesimplified.SettingsShortcut=Mate∞ 设置
english.SettingsShortcut=Mate∞ Settings
chinesesimplified.RemoveUserDataConfirm=是否同时删除 Mate∞ 的个人配置（settings.json）？%n%n点击「否」可保留您的指标开关、窗口偏移与音乐播放列表配置，方便下次重新安装时直接沿用。
english.RemoveUserDataConfirm=Do you also want to remove your personal Mate∞ settings (settings.json)?%n%nClick No to keep your metrics, taskbar layout, and music playlists for future reinstalls.

[Tasks]
Name: "autostart"; Description: "{cm:AutoStartProgram,{#AppName}}"; GroupDescription: "{cm:AutoStartProgramGroupDescription}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; 打包 stage 目录内的全部构建产物（MateInfinity.exe、MateInfinitySettings.exe、README.md、resources/）
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autoprograms}\{#AppName}\{cm:SettingsShortcut}"; Filename: "{app}\{#SettingsExeName}"
Name: "{autoprograms}\{#AppName}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Registry]
; 与 core/src/autostart.rs 保持完全一致的开机自启注册表项，卸载时自动清理
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "MateInfinity"; ValueData: """{app}\{#AppExeName}"""; Flags: uninsdeletevalue; Tasks: autostart
; 清理旧版 Tauri 安装遗留的 `Mate∞` 同名自启项（与 MateInfinity 并存会重复拉起监控，
; 触发单实例的“打开设置”信号，导致每次登录弹出设置窗口）
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Mate∞"; Flags: deletevalue
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"; ValueType: none; ValueName: "Mate∞"; Flags: deletevalue

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; 卸载时静默清理免 UAC 管理员启动计划任务（若存在）
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""\MateInfinity\LaunchElevated"" /F"; Flags: runhidden; RunOnceId: "RemoveMateInfinityElevatedTask"

[Code]
// 卸载完成后询问是否一并清理 %APPDATA%\com.creatwu.mateinfinity 个人配置目录（静默卸载时不删用户数据）
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ConfigDir: string;
begin
  if (CurUninstallStep = usPostUninstall) and (not UninstallSilent) then
  begin
    ConfigDir := ExpandConstant('{userappdata}\com.creatwu.mateinfinity');
    if DirExists(ConfigDir) then
    begin
      if MsgBox(ExpandConstant('{cm:RemoveUserDataConfirm}'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        DelTree(ConfigDir, True, True, True);
      end;
    end;
  end;
end;
