; Installer für tftp-NG (Inno Setup 6).
; Bauen:  cargo build --release
;         ISCC packaging\windows\tftp-ng.iss
; In der CI wird der Pfad zur exe mit /DAppExe=... übergeben. Die Version wird aus der exe gelesen,
; der Installer landet in target\installer.
;
; Standard: Installation für alle Benutzer nach C:\Program Files\tftp-NG, mit Freigabe in der
; Windows-Firewall. Die Konfiguration liegt dann pro Benutzer in %APPDATA%\tftp-NG (siehe
; tftp-ng.installed); die portable zip-Version bleibt davon unberührt.

#ifndef AppExe
  #define AppExe "..\..\target\release\tftp-ng.exe"
#endif
#define AppVersion GetStringFileInfo(AppExe, "ProductVersion")
#if AppVersion == ""
  #error Version nicht lesbar - zuerst "cargo build --release" ausführen.
#endif

[Setup]
AppId={{EF64A301-381C-4688-BF3F-C79C4056C526}
AppName=tftp-NG
AppVersion={#AppVersion}
AppVerName=tftp-NG {#AppVersion}
AppPublisher=R. Trunk
AppCopyright=© 2026 R. Trunk
AppPublisherURL=https://raytrunk.github.io/tftp-ng/
AppSupportURL=https://github.com/RayTrunk/tftp-ng/issues
AppUpdatesURL=https://github.com/RayTrunk/tftp-ng/releases
VersionInfoVersion={#AppVersion}
DefaultDirName={autopf}\tftp-NG
DisableProgramGroupPage=yes
ShowLanguageDialog=auto
; Für alle Benutzer mit Administratorrechten, damit die Firewall-Freigabe möglich ist.
; Im Dialog wählbar: nur für mich (dann ohne Firewall-Freigabe).
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\..\target\installer
OutputBaseFilename=tftp-ng-windows-x64-setup
SetupIconFile=..\..\assets\tftp-ng.ico
UninstallDisplayIcon={app}\tftp-ng.exe
UninstallDisplayName=tftp-NG
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"

[CustomMessages]
en.Firewall=Allow tftp-NG in the Windows Firewall (TFTP, HTTP, Syslog, DHCP/PXE)
de.Firewall=tftp-NG in der Windows-Firewall freigeben (TFTP, HTTP, Syslog, DHCP/PXE)
en.FirewallStatus=Adding the Windows Firewall rule...
de.FirewallStatus=Firewall-Freigabe wird eingerichtet ...

[Tasks]
Name: "firewall"; Description: "{cm:Firewall}"; Check: IsAdminInstallMode
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "tftp-ng.installed"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.de.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\THIRD-PARTY-LICENSES.html"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist

[Icons]
Name: "{autoprograms}\tftp-NG"; Filename: "{app}\tftp-ng.exe"
Name: "{autodesktop}\tftp-NG"; Filename: "{app}\tftp-ng.exe"; Tasks: desktopicon

[Run]
; Eine ältere Regel gleichen Namens zuerst entfernen, damit Updates keine Duplikate erzeugen.
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""tftp-NG"" program=""{app}\tftp-ng.exe"""; Flags: runhidden; Tasks: firewall
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""tftp-NG"" dir=in action=allow program=""{app}\tftp-ng.exe"" enable=yes"; StatusMsg: "{cm:FirewallStatus}"; Flags: runhidden; Tasks: firewall
Filename: "{app}\tftp-ng.exe"; Description: "{cm:LaunchProgram,tftp-NG}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""tftp-NG"" program=""{app}\tftp-ng.exe"""; Flags: runhidden; RunOnceId: "RemoveFirewallRule"; Check: IsAdminInstallMode
