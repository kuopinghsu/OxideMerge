; Built by the Windows CI job from the checked contents of the portable ZIP.
#if Arch == "arm64"
  #define TargetArchitecture "arm64"
#elif Arch == "x64"
  #define TargetArchitecture "x64compatible and not arm64"
#else
  #error Unknown Windows package architecture
#endif

[Setup]
AppId=OxideMerge
AppName=OxideMerge
AppVersion={#AppVersion}
VersionInfoVersion={#VersionNumber}
AppPublisher=OxideMerge
AppPublisherURL=https://github.com/kuopinghsu/OxideMerge
MinVersion=10.0
ArchitecturesAllowed={#TargetArchitecture}
ArchitecturesInstallIn64BitMode={#TargetArchitecture}
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
DefaultDirName={autopf}\OxideMerge
SetupIconFile=..\assets\oxidemerge.ico
UninstallDisplayIcon={app}\oxidemerge.exe
Compression=lzma2
SolidCompression=yes

[Files]
Source: "{#PackageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autodesktop}\OxideMerge"; Filename: "{app}\oxidemerge.exe"; WorkingDir: "{app}"
