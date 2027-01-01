[Setup]
AppId=cloud.agentslandscape.desktop
AppName=Landscape Desktop
AppVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\Landscape Desktop
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=Landscape-Windows-Setup
Compression=lzma2
SolidCompression=yes
UninstallDisplayIcon={app}\Landscape.exe

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\Landscape Desktop"; Filename: "{app}\Landscape.exe"

[Run]
Filename: "{app}\Landscape.exe"; Description: "Open Landscape Desktop"; Flags: postinstall nowait skipifsilent
