[Setup]
AppId=org.sgmy.aegisub-rust
AppName=Aegisub Rust
AppVersion={#AppVersion}
AppPublisher=Aegisub Rust contributors
AppPublisherURL=https://github.com/samgum/aegisub-rust
VersionInfoVersion={#AppVersion}
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Aegisub Rust
DisableProgramGroupPage=yes
DisableDirPage=no
UsePreviousLanguage=yes
ShowLanguageDialog=yes
SetupIconFile=..\..\assets\icons\aegisub.ico
UninstallDisplayIcon={app}\aegisub-rust.exe
WizardStyle=modern
ChangesAssociations=yes
Compression=lzma2/fast
SolidCompression=yes
OutputDir=..\..\dist
OutputBaseFilename=Aegisub-Rust-{#AppVersion}-x64-Setup

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "zh_CN"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
Name: "zh_TW"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"

[CustomMessages]
en.Associate=Register as an editor for ASS, SSA, SRT, LRC and TTML files
zh_CN.Associate=将 Aegisub Rust 注册为 ASS、SSA、SRT、LRC 和 TTML 文件的可选编辑器
zh_TW.Associate=將 Aegisub Rust 註冊為 ASS、SSA、SRT、LRC 和 TTML 檔案的可選編輯器
en.Subtitle=Subtitle file
zh_CN.Subtitle=字幕文件
zh_TW.Subtitle=字幕檔案

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked
Name: "associations"; Description: "{cm:Associate}"; Flags: unchecked

[Files]
Source: "{#Payload}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\Aegisub Rust"; Filename: "{app}\aegisub-rust.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\Aegisub Rust"; Filename: "{app}\aegisub-rust.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
; Only register our own ProgID, preserving the user's default handler.
Root: HKCU; Subkey: "Software\Classes\AegisubRust.Subtitle"; ValueType: string; ValueData: "{cm:Subtitle}"; Flags: uninsdeletekey; Tasks: associations
Root: HKCU; Subkey: "Software\Classes\AegisubRust.Subtitle\DefaultIcon"; ValueType: string; ValueData: """{app}\aegisub-rust.exe"",0"; Tasks: associations
Root: HKCU; Subkey: "Software\Classes\AegisubRust.Subtitle\shell\open\command"; ValueType: string; ValueData: """{app}\aegisub-rust.exe"" ""%1"""; Tasks: associations
Root: HKCU; Subkey: "Software\Classes\.ass\OpenWithProgids"; ValueType: string; ValueName: "AegisubRust.Subtitle"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associations
Root: HKCU; Subkey: "Software\Classes\.ssa\OpenWithProgids"; ValueType: string; ValueName: "AegisubRust.Subtitle"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associations
Root: HKCU; Subkey: "Software\Classes\.srt\OpenWithProgids"; ValueType: string; ValueName: "AegisubRust.Subtitle"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associations
Root: HKCU; Subkey: "Software\Classes\.lrc\OpenWithProgids"; ValueType: string; ValueName: "AegisubRust.Subtitle"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associations
Root: HKCU; Subkey: "Software\Classes\.ttml\OpenWithProgids"; ValueType: string; ValueName: "AegisubRust.Subtitle"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associations
