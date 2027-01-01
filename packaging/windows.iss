; Instalator dla Windows (Inno Setup 6). Nie wymaga uprawnień administratora.
; Użycie: iscc /DVersion=0.1.0 /DBin=FOLDER_Z_EXE packaging\windows.iss

#define Name "NotVanilla"

[Setup]
AppId={{6F3C6A52-9B0E-4C1B-9A57-2D6C0E5B7F31}
AppName={#Name}
AppVersion={#Version}
AppPublisher=Pineapple
AppPublisherURL=https://github.com/rybainformatyk/notvanilla
VersionInfoVersion={#Version}
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultDirName={autopf}\{#Name}
DisableProgramGroupPage=yes
DisableDirPage=auto
SetupIconFile=..\crates\gui\assets\notvanilla.ico
UninstallDisplayIcon={app}\notvanilla.exe
OutputDir=..\wydanie
OutputBaseFilename=NotVanilla-{#Version}-instalator-windows
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "pl"; MessagesFile: "compiler:Languages\Polish.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#Bin}\notvanilla.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\nv.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\wydanie\LICENCJE.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\notvanilla.exe"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\notvanilla.exe"; Tasks: desktopicon

[Run]
; Program sam zapisuje w rejestrze, że otwiera linki. Innego menedżera modów nie zastępuje.
Filename: "{app}\notvanilla.exe"; Parameters: "--links on"; Flags: runhidden
Filename: "{app}\notvanilla.exe"; Description: "{cm:LaunchProgram,{#Name}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\notvanilla.exe"; Parameters: "--links off"; Flags: runhidden; RunOnceId: "Linki"
