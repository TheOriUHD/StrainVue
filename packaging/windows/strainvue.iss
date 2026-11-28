; StrainVue installer (Inno Setup 6 or 7). Built by .github/workflows/windows.yml:
;   iscc /DVersion=0.0.1 /DStage=<folder with the files> /DOut=<output folder> strainvue.iss
; The stage folder holds strainvue.exe, sv.exe, gmsh.exe, the licences and examples\.

#ifndef Icon
  #define Icon "..\icons\strainvue.ico"
#endif
#ifndef Version
  #define Version "0.0.0"
#endif

[Setup]
AppId={{5C7D3E2A-8F1B-4E8C-9A47-3B2D9E6F1C08}
AppName=StrainVue
AppVersion={#Version}
AppPublisher=Philipp Henning Buß
AppPublisherURL=https://github.com/TheOriUHD/StrainVue
DefaultDirName={autopf}\StrainVue
DefaultGroupName=StrainVue
DisableProgramGroupPage=yes
; Install for this user without admin rights, or for everyone with them.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile={#Stage}\LICENSE.txt
OutputDir={#Out}
OutputBaseFilename=StrainVue-{#Version}-Setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\strainvue.exe
SetupIconFile={#Icon}
ChangesAssociations=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Stage}\strainvue.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\sv.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\gmsh.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\gmsh-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\examples\*"; DestDir: "{app}\examples"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{group}\StrainVue"; Filename: "{app}\strainvue.exe"
Name: "{group}\Uninstall StrainVue"; Filename: "{uninstallexe}"
Name: "{autodesktop}\StrainVue"; Filename: "{app}\strainvue.exe"; Tasks: desktopicon

[Registry]
; Double-clicking a .strainvue project opens it in StrainVue.
Root: HKA; Subkey: "Software\Classes\.strainvue"; ValueType: string; ValueName: ""; ValueData: "StrainVue.Project"; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\StrainVue.Project"; ValueType: string; ValueName: ""; ValueData: "StrainVue project"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\StrainVue.Project\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\strainvue.exe,0"
Root: HKA; Subkey: "Software\Classes\StrainVue.Project\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\strainvue.exe"" ""%1"""

[Run]
Filename: "{app}\strainvue.exe"; Description: "{cm:LaunchProgram,StrainVue}"; Flags: nowait postinstall skipifsilent
