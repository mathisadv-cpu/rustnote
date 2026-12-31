; Compilation : iscc /DVersion=1.0.0 installer\rustnote.iss
#ifndef Version
  #define Version "0.0.0"
#endif
[Setup]
AppId={{7C1E5D0A-93B4-4F0E-9A57-2D6B8E41C3F9}
AppName=RustNote
AppVersion={#Version}
AppPublisher=mathisadv-cpu
AppPublisherURL=https://github.com/mathisadv-cpu/rustnote
AppUpdatesURL=https://github.com/mathisadv-cpu/rustnote/releases
VersionInfoVersion={#Version}
DefaultDirName={autopf}\RustNote
DefaultGroupName=RustNote
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
LicenseFile=..\LICENSE
SetupIconFile=..\assets\rustnote.ico
UninstallDisplayIcon={app}\rustnote.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
ChangesAssociations=yes
CloseApplications=yes
OutputDir=..\dist
OutputBaseFilename=rustnote-setup

[Languages]
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
fr.OpenWith=Proposer RustNote dans le menu « Ouvrir avec » des fichiers texte
en.OpenWith=Offer RustNote in the "Open with" menu of text files
fr.Doc=Document texte
en.Doc=Text document

[Tasks]
Name: "openwith"; Description: "{cm:OpenWith}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\target\release\rustnote.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RustNote"; Filename: "{app}\rustnote.exe"
Name: "{autodesktop}\RustNote"; Filename: "{app}\rustnote.exe"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\RustNote.Document"; ValueType: string; ValueData: "{cm:Doc}"; Flags: uninsdeletekey; Tasks: openwith
Root: HKA; Subkey: "Software\Classes\RustNote.Document\DefaultIcon"; ValueType: string; ValueData: "{app}\rustnote.exe,0"; Tasks: openwith
Root: HKA; Subkey: "Software\Classes\RustNote.Document\shell\open\command"; ValueType: string; ValueData: """{app}\rustnote.exe"" ""%1"""; Tasks: openwith
Root: HKA; Subkey: "Software\RustNote\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "RustNote"; Flags: uninsdeletekey; Tasks: openwith
Root: HKA; Subkey: "Software\RustNote\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "RustNote"; Tasks: openwith
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "RustNote"; ValueData: "Software\RustNote\Capabilities"; Flags: uninsdeletevalue; Tasks: openwith
#define Ext(str E) \
  'Root: HKA; Subkey: "Software\Classes\' + E + '\OpenWithProgids"; ValueType: string; ValueName: "RustNote.Document"; ValueData: ""; Flags: uninsdeletevalue; Tasks: openwith' + NewLine + \
  'Root: HKA; Subkey: "Software\RustNote\Capabilities\FileAssociations"; ValueType: string; ValueName: "' + E + '"; ValueData: "RustNote.Document"; Tasks: openwith'
#emit Ext(".txt")
#emit Ext(".md")
#emit Ext(".log")
#emit Ext(".ini")
#emit Ext(".cfg")
#emit Ext(".csv")
#emit Ext(".json")
#emit Ext(".xml")
#emit Ext(".toml")
#emit Ext(".yml")

[Run]
Filename: "{app}\rustnote.exe"; Description: "{cm:LaunchProgram,RustNote}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\rustnote.exe"; Flags: nowait runasoriginaluser; Check: Relaunch

[Code]
function Relaunch: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;

{ Mise à jour lancée depuis RustNote : attendre qu'il ait fini de se fermer. }
function InitializeSetup: Boolean;
var I: Integer;
begin
  I := 0;
  while Relaunch and CheckForMutexes('RustNote.Instance') and (I < 75) do begin
    Sleep(200);
    I := I + 1;
  end;
  Result := True;
end;
