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
WizardStyle=modern
SetupIconFile=landscape.ico
UninstallDisplayIcon={app}\Landscape.exe

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userdesktop}\Landscape Desktop"; Filename: "{app}\Landscape.exe"; IconFilename: "{app}\Landscape.exe"; Tasks: desktopicon
Name: "{userprograms}\Landscape Desktop"; Filename: "{app}\Landscape.exe"

[Run]
Filename: "{app}\Landscape.exe"; Description: "Open Landscape Desktop"; Flags: postinstall nowait skipifsilent
