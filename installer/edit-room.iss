; Інсталятор Edit Room для Windows (Inno Setup 6).
; Збирається в GitHub Actions: iscc /DAppVersion=0.2.0 /DSourceDir=..\dist installer\edit-room.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist"
#endif

[Setup]
AppId={{6E1C7A2B-3F4D-4B8E-9C1A-ED17A0000001}
AppName=Edit Room
AppVersion={#AppVersion}
AppPublisher=Edit Room
DefaultDirName={autopf}\Edit Room
DefaultGroupName=Edit Room
SetupIconFile=..\app\assets\icon.ico
UninstallDisplayIcon={app}\edit-room.exe
OutputDir=..\out
OutputBaseFilename=EditRoom-Setup-{#AppVersion}
Compression=lzma2/ultra64
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
WizardStyle=modern
ChangesAssociations=yes

[Languages]
Name: "ukrainian"; MessagesFile: "compiler:Languages\Ukrainian.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#SourceDir}\edit-room.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\edit-room-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\ffmpeg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\ffprobe.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\FFMPEG-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Edit Room"; Filename: "{app}\edit-room.exe"
Name: "{group}\{cm:UninstallProgram,Edit Room}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Edit Room"; Filename: "{app}\edit-room.exe"; Tasks: desktopicon

[Registry]
; Відкриття проєктів *.erproj подвійним кліком.
Root: HKA; Subkey: "Software\Classes\.erproj"; ValueType: string; ValueName: ""; ValueData: "EditRoom.Project"; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\EditRoom.Project"; ValueType: string; ValueName: ""; ValueData: "Проєкт Edit Room"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\EditRoom.Project\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\edit-room.exe,0"
Root: HKA; Subkey: "Software\Classes\EditRoom.Project\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\edit-room.exe"" ""%1"""

[Run]
; Підключення до Claude Desktop / Claude Code (MCP): Claude монтує через підписку.
Filename: "{app}\edit-room-mcp.exe"; Parameters: "--install"; Description: "Підключити до Claude Desktop і Claude Code"; Flags: postinstall runhidden waituntilterminated skipifsilent
Filename: "{app}\edit-room.exe"; Description: "{cm:LaunchProgram,Edit Room}"; Flags: nowait postinstall skipifsilent
