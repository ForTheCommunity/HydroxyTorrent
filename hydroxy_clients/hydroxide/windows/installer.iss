; Script for Inno Setup
; This script creates a Windows installer for the Hydroxy Torrent (Hydroxide) application.

#ifndef AppVersion
; Fallback AppVersion
  #define AppVersion "0.0.0"
#endif

#define MyAppName "Hydroxy Torrent"
#define MyAppPublisher "ForTheCommunity"
#define MyAppURL "https://gitlab.com/ForTheCommunity/Hydroxy_Torrent"
#define MyAppExeName "hydroxy_torrent.exe"

[Setup]
AppId={{8a4e3f21-6c9b-4d7e-9b12-3f5a8c4e2d10}}
AppName={#MyAppName}
AppVersion={#AppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
OutputDir=..\installers
OutputBaseFilename=hydroxy_torrent_x86_64_windows_setup
Compression=lzma
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\{#MyAppExeName}
SetupIconFile=runner\resources\app_icon.ico
ChangesAssociations=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "associate_torrent"; Description: "Associate .torrent files with {#MyAppName}"; GroupDescription: "File & protocol associations:"
Name: "associate_magnet"; Description: "Handle magnet: links with {#MyAppName}"; GroupDescription: "File & protocol associations:"

[Files]
Source: "..\build\windows\x64\runner\Release\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; .torrent file association
Root: HKA; Subkey: "Software\Classes\.torrent"; ValueType: string; ValueName: ""; ValueData: "HydroxyTorrent.Torrent"; Flags: uninsdeletevalue; Tasks: associate_torrent
Root: HKA; Subkey: "Software\Classes\HydroxyTorrent.Torrent"; ValueType: string; ValueName: ""; ValueData: "BitTorrent File"; Flags: uninsdeletekey; Tasks: associate_torrent
Root: HKA; Subkey: "Software\Classes\HydroxyTorrent.Torrent\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate_torrent
Root: HKA; Subkey: "Software\Classes\HydroxyTorrent.Torrent\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate_torrent

; magnet: URI scheme association
Root: HKA; Subkey: "Software\Classes\magnet"; ValueType: string; ValueName: ""; ValueData: "URL:Magnet Protocol"; Flags: uninsdeletekey; Tasks: associate_magnet
Root: HKA; Subkey: "Software\Classes\magnet"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Tasks: associate_magnet
Root: HKA; Subkey: "Software\Classes\magnet\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName},0"; Tasks: associate_magnet
Root: HKA; Subkey: "Software\Classes\magnet\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate_magnet

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
