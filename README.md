# tftp-NG

Portabler, moderner Nachfolger für `tftpd64` – eine einzelne Executable (Windows & Linux)
mit GUI für Ad-hoc-Einsätze und Headless-Modus für Automatisierung.

| Dienst | Funktionen |
|---|---|
| **TFTP** | RFC 1350, Option-Negotiation RFC 2347/2348/2349 (`blksize`, `tsize`, `timeout`), RFC 7440 `windowsize`, Read-Only als Standard, Upload-Jail, Path-Traversal-Schutz, netascii |
| **HTTP** | GET/HEAD mit `Range`, Verzeichnislisten, UEFI-HTTP-Boot, optionaler PUT/POST-Upload ins Jail |
| **Templates** | Fehlende Gerätedateien (`SEP<MAC>.cnf.xml`, `<MAC>.cfg` …) aus Vorlagen mit Platzhaltern rendern |
| **ISO-Mount** | `.iso`-Images ohne Entpacken unter `/iso/<name>/` per TFTP und HTTP ausliefern |
| **Syslog** | RFC 3164 & 5424, Filter nach Severity/Quelle/Volltext, Export, Mitschnitt in Datei |
| **DHCP / ProxyDHCP** | Pool, Option 66/67, Architektur-Erkennung (Option 93), iPXE-Chainload-Weiche (Option 77), UEFI-HTTP-Boot (Option 60 `HTTPClient`), PXE-Port 4011 |
| **Diagnose** | Rogue-DHCP-Scan, Port-Konflikte, TFTP-Loopback-Test, Firewall-Hinweise |
| **Leitplanken** | Auto-Shutdown-Timer, IP-/CIDR-Whitelist, kein Überschreiben vorhandener Uploads, Full-DHCP weicht bei fremdem DHCP-Server automatisch auf ProxyDHCP aus |

## Bauen

```bash
cargo build --release                       # Windows: target\release\tftp-ng.exe (statische CRT, mit Icon)
cargo build --release --target x86_64-unknown-linux-gnu    # Linux mit GUI (benötigt nur libc + System-OpenGL)
cargo build --release --no-default-features --target x86_64-unknown-linux-musl   # Linux headless, voll statisch
```

## Start

```bash
tftp-ng                                   # GUI
tftp-ng --headless                        # Dienste ohne GUI, bis Ctrl+C / Auto-Shutdown
tftp-ng --headless -p pxe-install -i 192.168.10.1 -r D:\images --auto-shutdown 60
tftp-ng --probe                           # Selbsttest; Exit-Code 0 = OK, 1 = Warnungen, 2 = Fehler
tftp-ng --list-profiles | --list-interfaces
```

Beim ersten Start entsteht `tftp-ng.toml` **neben der Executable** mit den Profilen
`default`, `pxe-install`, `voip-provisioning` und `router-recovery`. Relative Pfade beziehen
sich auf diesen Ordner – Exe, Konfiguration und Root können gemeinsam auf einen USB-Stick.
CLI-Angaben (`-i`, `-r`, `--auto-shutdown`) überschreiben das Profil nur für die Sitzung.

## Konfiguration (Auszug)

```toml
active_profile = "pxe-install"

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

[profiles.pxe-install.dhcp]
enabled = true
mode = "proxy"                    # oder "full" (eigener Adresspool – nur in isolierten Netzen!)
rogue_guard = true                # nur "full": antwortet beim Start ein fremder DHCP-Server,
                                  # wird automatisch auf ProxyDHCP umgeschaltet (keine Adressvergabe)

[profiles.pxe-install.dhcp.boot]
bios = "undionly.kpxe"            # Option 93 = 0x0000
uefi_x64 = "ipxe.efi"             # 0x0007 / 0x0009
uefi_arm64 = "bootaa64.efi"       # 0x000B
ipxe_script = "boot.ipxe"         # wenn bereits iPXE anfragt (Option 77)
fallback = "undionly.kpxe"

[profiles.pxe-install.security]
allowed_clients = ["192.168.10.0/24"]
```

Unbekannte Schlüssel werden abgelehnt (Tippfehler-Schutz); fehlende Werte erhalten Defaults.

### Template-Platzhalter

`{{CLIENT_IP}}`, `{{CLIENT_MAC}}` (`aa:bb:…`), `{{CLIENT_MAC_RAW}}`, `{{CLIENT_MAC_UPPER}}`,
`{{SERVER_IP}}`, `{{FILENAME}}`, `{{TIMESTAMP}}` (RFC 3339), `{{DATE}}`. Die MAC stammt aus der
DHCP-Lease-Tabelle oder wird aus dem Dateinamen gelesen.

## Hinweise für den Betrieb

* **Ports < 1024 unter Linux** (69, 67, 514) benötigen Root oder
  `sudo setcap 'cap_net_bind_service=+ep' ./tftp-ng`; alternativ Syslog auf 1514.
* **Windows-Firewall:** `--probe` prüft, ob eine Eingangsregel existiert, und nennt den
  passenden `netsh`-Befehl.
* **Mehrere Netzwerkkarten:** Für DHCP/ProxyDHCP ein konkretes Interface wählen – die
  Server-Adresse (Option 54/66) wird sonst geraten.
* **Startzeit:** tftp-NG selbst ist nach ~1 ms initialisiert und rendert den ersten Frame
  in ~4 ms; die Erzeugung von Fenster und OpenGL-Kontext hängt vom Grafiktreiber ab
  (Testsystem mit AMD-Treiber: ~170 ms). Mit `-v` werden die Messpunkte geloggt.

## Entwicklung

```bash
cargo test                        # Unit- und End-to-End-Tests (TFTP inkl. Paketverlust, HTTP, ISO, DHCP-Logik)
cargo clippy --all-targets -- -D warnings
```

Architektur: `src/servers/{tftp,http,syslog,dhcp}` (Dienste), `src/vfs` (Pfadschutz, ISO, Templates),
`src/supervisor.rs` (Start/Stopp, Auto-Shutdown), `src/diag.rs` (Selbsttest), `src/gui` (egui).

## Lizenz

Wahlweise unter [MIT](LICENSE-MIT) oder [Apache-2.0](LICENSE-APACHE).
