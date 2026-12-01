# tftp-NG

*[English](README.md) · Deutsch*

© 2026 R. Trunk · wahlweise unter MIT- oder Apache-2.0-Lizenz

Portabler Nachfolger für `tftpd64`: eine einzelne Executable für Windows und Linux,
mit GUI für Ad-hoc-Einsätze und Headless-Modus für Automatisierung.
Projektseite: **https://raytrunk.github.io/tftp-ng/de/**

![tftp-NG: Live-Log mit TFTP-, HTTP-, DHCP- und Syslog-Verkehr](docs/screenshots/de-dashboard.png)

Die Executable enthält TFTP-, HTTP-, Syslog- und DHCP/ProxyDHCP-Server; dazu kommen Templates,
ISO-Mount, Diagnose und Leitplanken:

| Bereich | Funktionen |
|---|---|
| **TFTP** | RFC 1350, Option-Negotiation RFC 2347/2348/2349 (`blksize`, `tsize`, `timeout`), RFC 7440 `windowsize`, standardmäßig nur lesend, Upload-Jail, Path-Traversal-Schutz, netascii |
| **HTTP** | GET/HEAD mit `Range`, Verzeichnislisten, UEFI-HTTP-Boot, optionaler PUT/POST-Upload ins Jail |
| **Templates** | Fehlende Gerätedateien (`SEP<MAC>.cnf.xml`, `<MAC>.cfg` …) aus Vorlagen mit Platzhaltern rendern |
| **ISO-Mount** | `.iso`-Images (ISO9660, Joliet, Rock Ridge, UDF) ohne Entpacken unter `/iso/<name>/` per TFTP und HTTP ausliefern, das ganze Image als `/iso/<name>.iso`; solange kein eigenes `boot.ipxe` vorliegt, erzeugt tftp-NG ein iPXE-Bootmenü für Debian-Live-, Ubuntu-, Arch-, Fedora/RHEL- und Windows-ISOs (siehe [Bootmenü](#bootmenü-für-eingebundene-isos)) |
| **Syslog** | RFC 3164 & 5424, Filter nach Schweregrad, Quelle und Volltext, Export, Mitschnitt in Datei |
| **DHCP / ProxyDHCP** | Pool, Option 66/67, Architektur-Erkennung (Option 93), iPXE-Chainload-Weiche (Option 77), UEFI-HTTP-Boot (Option 60 `HTTPClient`), PXE-Port 4011 |
| **Diagnose** | Rogue-DHCP-Scan mit MAC und Hersteller des fremden Servers, Port-Konflikte, TFTP-Loopback-Test, Firewall-Hinweise |
| **Leitplanken** | Auto-Shutdown-Timer, IP-/CIDR-Whitelist, kein Überschreiben vorhandener Uploads, Full-DHCP läuft bei fremdem DHCP-Server für die Sitzung als ProxyDHCP; lässt sich das nicht prüfen, startet DHCP gar nicht (`rogue_guard`) |

## Screenshots

| | |
|---|---|
| ![Tab TFTP & HTTP mit ISO-Mount, Template-Regeln und Transfers](docs/screenshots/de-services.png) | ![Tab DHCP / PXE mit Bootdateien je Architektur und PXE-Clients](docs/screenshots/de-dhcp.png) |
| TFTP & HTTP: ISO-Mount, Templates, Transfers | DHCP / PXE: Bootdatei je Architektur, PXE-Clients |
| ![Tab Syslog mit Meldungen von Switches, Telefonen und einer USV](docs/screenshots/de-syslog.png) | ![Eingebaute Hilfe, Kapitel „Bootmenü für ISOs“](docs/screenshots/de-help.png) |
| Syslog mit Filter nach Schweregrad | Eingebaute Hilfe (F1) |

## Download

Fertige Builds für Windows x64, Linux x64 (mit GUI) und Linux x64 headless (musl, statisch)
liegen unter [Releases](https://github.com/RayTrunk/tftp-ng/releases), jeweils mit `SHA256SUMS.txt`.
Die Windows-Exe ist nicht signiert; SmartScreen fragt deshalb beim ersten Start nach.

Für Windows gibt es zwei Varianten:

* **Portabel** (`tftp-ng-windows-x64.zip`): entpacken und starten. Die `tftp-ng.toml` liegt neben der
  Exe; Programm, Konfiguration und Root passen so zusammen auf einen USB-Stick.
* **Installer** (`tftp-ng-windows-x64-setup.exe`): installiert für alle Benutzer nach
  `C:\Program Files\tftp-NG`, mit Startmenü-Eintrag und auf Wunsch einer Freigabe in der Windows-Firewall
  (braucht Administratorrechte; die Deinstallation entfernt die Freigabe wieder). Die Konfiguration liegt
  dann pro Benutzer in `%APPDATA%\tftp-NG\tftp-ng.toml`. „Nur für mich installieren“ geht ohne
  Administratorrechte, dann aber ohne Firewall-Freigabe.

Mit [Scoop](https://scoop.sh) (portable Version, Updates über `scoop update`):

```powershell
scoop bucket add tftp-ng https://github.com/RayTrunk/tftp-ng
scoop install tftp-ng/tftp-ng
```

## Bauen mit Cargo

```bash
cargo build --release                       # Windows: target\release\tftp-ng.exe (statische CRT, mit Icon)
cargo build --release --target x86_64-unknown-linux-gnu    # Linux mit GUI
cargo build --release --no-default-features --target x86_64-unknown-linux-musl   # Linux headless, voll statisch
```

Die CI baut und testet jeden Push unter Windows und Linux (alle Tests, Clippy, Smoke-Test der Binary)
und baut alle drei Ziele. Unter Linux noch nicht ausprobiert sind die GUI, das Binden der Ports 67/69
und PXE im echten Netz. Die GUI lädt unter Linux zur Laufzeit die X11- bzw. Wayland- und
OpenGL-Bibliotheken des Systems.

## Starten: GUI, Headless, Selbsttest

```bash
tftp-ng                                   # GUI
tftp-ng --headless                        # Dienste ohne GUI, bis Ctrl+C / Auto-Shutdown
# Profil, Interface, Root-Verzeichnis und Auto-Stopp nach 60 Minuten für diese Sitzung
# (unter Linux brauchen die Ports 67/69 Root-Rechte oder setcap, siehe „Betrieb“):
tftp-ng --headless -p pxe-install -i 192.168.10.1 -r /srv/tftp --auto-shutdown 60
tftp-ng --probe                           # Selbsttest; Exit-Code 0 = OK, 1 = Warnungen, 2 = Fehler
tftp-ng --list-profiles                   # Profile auflisten (legt tftp-ng.toml an, falls sie fehlt)
tftp-ng --list-interfaces                 # IPv4-Interfaces des Systems
tftp-ng --download-ipxe                   # fehlende iPXE-Bootdateien und wimboot ins Root laden (ipxe.org/GitHub)
tftp-ng --lang en                         # Sprache für diese Sitzung: auto, de oder en
```

**Sprache:** Oberfläche, Meldungen, Logs und CLI-Hilfe gibt es auf Deutsch und Englisch. Standard ist
`language = "auto"` in `tftp-ng.toml`: Deutsch, wenn das System Deutsch spricht, sonst Englisch.
Umschalten geht auch in der GUI (Tab „Einstellungen“) oder mit `--lang`.

**Tab „Einstellungen“:** Design, Zoom (75–200 %) und Sprache, der Pfad der Konfigurationsdatei sowie
„Über“ mit Autor, Lizenz und Links zu den Lizenztexten. Neben dem Standarddesign „tftp-NG“ (neutrales
Graphit) gibt es die Designs aus Quillpad: Hell, Dunkel, Solarized hell/dunkel, Nord, Monokai, Sepia,
Hoher Kontrast und Windows 98 (nur Farben, ohne 3D-Kanten). Ein Test prüft, dass Text in jedem Design
lesbar bleibt (WCAG-Kontrast).

**Tab „Hilfe“ (F1):** die Bedienungsanleitung in der gewählten Sprache, nach Kapiteln gegliedert und
durchsuchbar. Der Text steht in [`docs/help.de.md`](docs/help.de.md) und [`docs/help.en.md`](docs/help.en.md)
und ist ins Programm eingebettet, er funktioniert also auch ohne Internet.

Beim ersten Start entsteht `tftp-ng.toml` neben der Executable mit den Profilen
`default`, `pxe-install`, `voip-provisioning`, `router-recovery` und `syslog-collector`. Relative Pfade in der
Konfiguration beziehen sich auf diesen Ordner; Exe, Konfiguration und Root-Verzeichnis können so gemeinsam
auf einen USB-Stick. Ein relatives `-r` bezieht sich dagegen auf das aktuelle Arbeitsverzeichnis.
CLI-Angaben (`-p`, `-i`, `-r`, `--auto-shutdown`) gelten nur für die Sitzung: „Speichern“ in der GUI
schreibt sie nicht in die Datei, solange man das jeweilige Feld nicht selbst ändert.

## Konfiguration in `tftp-ng.toml`

Der Auszug zeigt das Profil `pxe-install` mit TFTP, HTTP, ProxyDHCP und Bootdateien je Client-Architektur:

```toml
language = "auto"                 # auto, de oder en
active_profile = "pxe-install"

[ui]
theme = "tftp-ng"                 # tftp-ng, light, dark, solarized-light, solarized-dark, nord,
                                  # monokai, sepia, high-contrast, win98
zoom = 1.0

[profiles.pxe-install]
interface = "192.168.10.1"        # 0.0.0.0 = alle Interfaces
root_dir = "tftp-root"
upload_dir = "uploads"            # Write-Jail, immer unterhalb von root_dir
auto_shutdown_minutes = 60
iso_mounts = ["isos/ubuntu-24.04.iso"]   # → /iso/ubuntu-24.04/...

[profiles.pxe-install.tftp]
allow_write = false
max_windowsize = 64

[profiles.pxe-install.http]
enabled = true
port = 8080
boot_menu = true                  # fehlt boot.ipxe: Menü für die eingebundenen ISOs erzeugen
windows_share = ''                # z. B. '\\server\win11': Windows-Setup installiert von dieser SMB-Freigabe

[profiles.pxe-install.dhcp]
enabled = true
mode = "proxy"                    # oder "full" (eigener Adresspool – nur in isolierten Netzen!)
rogue_guard = true                # nur "full": antwortet beim Start ein fremder DHCP-Server, läuft
                                  # DHCP als ProxyDHCP (keine Adressvergabe); scheitert die Prüfung,
                                  # startet DHCP nicht

[profiles.pxe-install.dhcp.boot]
bios = "undionly.kpxe"            # Option 93 = 0x0000
uefi_x64 = "ipxe.efi"             # 0x0007 / 0x0009
uefi_arm64 = "bootaa64.efi"       # 0x000B
ipxe_script = "boot.ipxe"         # wenn bereits iPXE anfragt (Option 77)
fallback = "undionly.kpxe"

[profiles.pxe-install.security]
allowed_clients = ["192.168.10.0/24"]
```

Unbekannte Schlüssel werden abgelehnt (Tippfehler-Schutz); fehlende Werte erhalten Standardwerte.

### Template-Platzhalter

In Vorlagen stehen diese Platzhalter zur Verfügung:
`{{CLIENT_IP}}`, `{{CLIENT_MAC}}` (`aa:bb:…`), `{{CLIENT_MAC_RAW}}` (`aabb…`), `{{CLIENT_MAC_UPPER}}` (`AABB…`),
`{{SERVER_IP}}`, `{{FILENAME}}`, `{{TIMESTAMP}}` (RFC 3339, lokale Zeit), `{{DATE}}` (`YYYY-MM-DD`). Die MAC stammt aus der
DHCP-Lease-Tabelle oder wird aus dem Dateinamen gelesen.

## Bootmenü für eingebundene ISOs

Fehlt das iPXE-Skript (`dhcp.boot.ipxe_script`, meist `boot.ipxe`) im Root-Verzeichnis, erzeugt tftp-NG ein Menü
aus den eingebundenen ISOs. Kernel und Initrd kommen per HTTP aus der ISO, das Root-Dateisystem lädt das System
danach selbst. In QEMU mit den genannten ISOs getestet (BIOS, iPXE):

| System | erkannt an | So wird das Root-Dateisystem geladen | Getestet mit |
|---|---|---|---|
| Debian Live (Kali, Clonezilla …) | `live/vmlinuz*`, `live/*.squashfs` | `fetch=` lädt das squashfs | Butterbian (echte Hardware, UEFI) |
| Ubuntu, Mint, Zorin (casper) | `casper/vmlinuz*` | `url=` lädt die **ganze ISO in den RAM**: Der Client braucht etwa die doppelte ISO-Größe an RAM | Rescuezilla 2.6.2 (Ubuntu 26.04) mit 6 GB |
| Arch Linux und archiso-Ableger | `<dir>/boot/x86_64/vmlinuz*` und `<dir>/x86_64/airootfs.*` | `archiso_http_srv=` | Arch 2026.08, SystemRescue 13.01 |
| Fedora, RHEL, Alma, Rocky | `images/pxeboot/vmlinuz` oder `boot/x86_64/loader/linux` | Live: `root=live:` mit `LiveOS/squashfs.img`; Installations-DVD: `inst.repo=` | Fedora 44 COSMIC Live |
| Windows, WinPE | `sources/boot.wim`, `boot/bcd`, `boot/boot.sdi` | [wimboot](https://ipxe.org/wimboot) (`wimboot` im Root: „Herunterladen“ im Tab DHCP / PXE oder `--download-ipxe`) | Windows 11 25H2 (UEFI, bis `install.bat`) |

**Windows-Setup braucht eine SMB-Freigabe.** Die `boot.wim` einer Installations-ISO startet nur Windows PE mit
Setup; Setup sucht danach `sources/install.wim`, und die können TFTP und HTTP nicht liefern. Den Inhalt der ISO auf
eine Freigabe kopieren und diese als `windows_share` eintragen (GUI: Tab „Dienste“, HTTP). tftp-NG schleust dann über
wimboot eine `winpeshl.ini` und eine `install.bat` ein; sie starten das Netzwerk (`wpeinit`), verbinden die Freigabe
mit `net use` (fragt bei Bedarf Benutzer und Passwort ab) und rufen von dort `setup.exe` auf, nach
[ipxe.org/howto/winpe](https://ipxe.org/howto/winpe). Ohne Freigabe bootet der Eintrag trotzdem Windows PE; für
Rettungs-ISOs auf WinPE-Basis reicht das.

wimboot braucht ein aktuelles iPXE. Das alte iPXE-ROM in QEMU-/Proxmox-VMs meldet sich als iPXE und bekommt deshalb
das Menü direkt; wimboot bricht unter BIOS dann mit „Bad CPIO magic“ ab. Echte PXE-Clients laden zuerst
`undionly.kpxe` bzw. `ipxe.efi` von tftp-NG und sind nicht betroffen.

Nicht erkannt: Manjaro/miso, Artix, Alpine, der Debian-Installer (netinst) und Installer mit eigenem Aufbau.
Dafür ein eigenes `boot.ipxe` schreiben.

## Betrieb: Ports, Firewall, Netzwerkkarten, Startzeit

* **Ports < 1024 unter Linux** (69, 67, 514) benötigen Root-Rechte oder
  `sudo setcap 'cap_net_bind_service=+ep' ./tftp-ng`; alternativ Syslog auf 1514.
* **Windows-Firewall:** `--probe` prüft, ob eine Eingangsregel existiert, und nennt den
  passenden `netsh`-Befehl.
* **Mehrere Netzwerkkarten:** Für DHCP/ProxyDHCP ein konkretes Interface wählen, sonst wird
  die Server-Adresse (Option 54/66) geraten.
* **Startzeit:** Auf dem Testsystem (AMD-Grafiktreiber) erscheint das Fenster nach rund 175 ms.
  Davon braucht tftp-NG selbst ~1 ms zur Initialisierung und ~4 ms für den ersten Frame; den Rest
  kostet das Anlegen von Fenster und OpenGL-Kontext im Grafiktreiber. Mit `-v` werden die Messpunkte geloggt.

## Tests und Codestruktur

```bash
cargo test                        # Unit- und End-to-End-Tests (TFTP inkl. Paketverlust, HTTP, ISO, DHCP-Logik)
cargo clippy --all-targets -- -D warnings
```

Die Dienste liegen in `src/servers/{tftp,http,syslog,dhcp}`, Pfadschutz, ISO und Templates in `src/vfs`,
Start/Stopp und Auto-Shutdown in `src/supervisor.rs`, der Selbsttest in `src/diag.rs` und die GUI (egui) in `src/gui`.

## Autor und Lizenz

© 2026 R. Trunk. tftp-NG steht wahlweise unter der [MIT-Lizenz](LICENSE-MIT) oder der
[Apache License 2.0](LICENSE-APACHE). Die Software wird ohne jede Gewährleistung bereitgestellt.
`tftp-ng --version` und der Tab „Einstellungen“ zeigen dieselben Angaben.

Enthaltene Daten: Die Herstellerliste stammt aus der IEEE-Registrierung (MA-L), die Farbdesigns außer
„tftp-NG“ aus Quillpad (R. Trunk). Die verwendeten Bibliotheken (egui, tokio, axum, clap u. a.) stehen
unter MIT- bzw. Apache-2.0-Lizenz; deren Lizenzen gelten für ihren Code. Jedes Release-Paket enthält
`THIRD-PARTY-LICENSES.html` mit den Lizenztexten aller enthaltenen Bibliotheken (erzeugt mit
[cargo-about](https://github.com/EmbarkStudios/cargo-about), Konfiguration in `about.toml`).
