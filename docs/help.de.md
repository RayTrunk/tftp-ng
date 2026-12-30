# tftp-NG Hilfe

## Schnellstart

1. Oben ein **Profil** wählen, zum Beispiel `pxe-install` zum Booten über das Netz oder `default` für einfaches TFTP.
2. Das **Interface** wählen, auf dem die Dienste lauschen. `0.0.0.0` heißt alle Netzwerkkarten. Für DHCP besser eine bestimmte Karte wählen.
3. Das **Root-Verzeichnis** festlegen. Daraus liefern TFTP und HTTP die Dateien.
4. **Dienste starten** drücken. Im Tab „Dashboard / Live-Log“ erscheinen Anfragen und Transfers sofort.
5. Änderungen mit **Speichern** dauerhaft in `tftp-ng.toml` übernehmen.

Vor dem ersten Einsatz in einem fremden Netz lohnt sich der Selbsttest im Tab „Diagnose & Sicherheit“.

## Profile und Konfigurationsdatei

Alle Einstellungen stehen in `tftp-ng.toml` neben dem Programm. Bei der installierten Version (Setup) liegt die Datei stattdessen in `%APPDATA%\tftp-NG`. Den genauen Pfad zeigt der Tab „Einstellungen“. Fehlt die Datei, legt tftp-NG sie mit fünf Profilen an:

- `default`: TFTP und HTTP, nur lesen
- `pxe-install`: Netzwerk-Boot mit ProxyDHCP und HTTP
- `voip-provisioning`: Telefone mit gerätespezifischen Templates versorgen
- `router-recovery`: Firmware per TFTP auf Router und Switches spielen
- `syslog-collector`: Syslog-Meldungen auf UDP 514 sammeln und nach `syslog.log` schreiben

Über **Verwalten…** lassen sich Profile umbenennen, kopieren und löschen. Relative Pfade beziehen sich auf den Ordner der Konfigurationsdatei. So können Programm, Konfiguration und Root zusammen auf einem USB-Stick liegen.

Werte von der Kommandozeile (`-p`, `-i`, `-r`, `--auto-shutdown`, `--lang`) gelten nur für die Sitzung. „Speichern“ schreibt sie nur, wenn du das Feld selbst änderst.

## Dashboard und Live-Log

Das Dashboard zeigt aktive Transfers, DHCP/PXE-Clients, Syslog-Meldungen und die verbleibende Zeit bis zum Auto-Stopp. Darunter läuft das Log aller Dienste.

- Mit den Dienst-Schaltern blendest du einzelne Dienste aus.
- **Suche** filtert nach Text, **Mitlaufen** springt immer zur neuesten Zeile.
- **Exportieren…** speichert das Log als Textdatei.

## TFTP

TFTP lauscht standardmäßig auf UDP-Port 69 und ist **nur lesend**. Unterstützt werden `blksize`, `tsize`, `timeout` und `windowsize`. Pfade außerhalb des Root-Verzeichnisses werden abgewiesen.

- **Schreiben (WRQ) erlauben**: Clients dürfen Dateien hochladen, aber nur ins Upload-Verzeichnis.
- Vorhandene Dateien werden nie überschrieben, außer du schaltest **überschreiben** ein.
- Die Tabelle unten zeigt laufende und abgeschlossene Transfers mit Fortschritt.

## HTTP

HTTP liefert dieselben Dateien wie TFTP, standardmäßig auf TCP-Port 8080. Es unterstützt `Range`-Anfragen und Verzeichnislisten. iPXE und UEFI-HTTP-Boot laden große Dateien wie Kernel und initrd über HTTP deutlich schneller als über TFTP.

Uploads per PUT oder POST lassen sich einschalten. Sie landen ebenfalls nur im Upload-Verzeichnis.

## ISO-Images einbinden

ISO-Images werden nicht entpackt, sondern direkt ausgeliefert. Im Tab „TFTP & HTTP“ den Pfad zur `.iso` eintragen und **Hinzufügen** drücken.

- Inhalt: `/iso/<name>/…` über TFTP und HTTP
- Das ganze Image: `/iso/<name>.iso`
- Unterstützt: ISO9660, Joliet, Rock Ridge und UDF (Windows-ISOs)

## Bootmenü für ISOs

Liegt im Root kein eigenes `boot.ipxe`, erzeugt tftp-NG ein iPXE-Menü aus den eingebundenen ISOs. Erkannt werden:

| System | Hinweis |
|---|---|
| Debian Live, Kali, Clonezilla | lädt das squashfs per HTTP |
| Ubuntu, Mint, Zorin | lädt die ganze ISO in den RAM: etwa doppelte ISO-Größe an RAM nötig |
| Arch Linux, SystemRescue, archiso | lädt das Root-Dateisystem per HTTP |
| Fedora, RHEL, Alma, Rocky | Live-Image oder Installer mit `inst.repo=` |
| Windows, WinPE | braucht die Datei `wimboot` im Root |

Nicht erkannt werden Manjaro, Artix, Alpine und der Debian-Installer. Dafür ein eigenes `boot.ipxe` schreiben.

## Windows über das Netz installieren

Das Bootmenü startet Windows PE mit Setup aus der ISO. Die eigentlichen Installationsdateien (`sources/install.wim`) kann Setup aber nicht über TFTP oder HTTP holen.

1. Den Inhalt der Windows-ISO in eine SMB-Freigabe kopieren, zum Beispiel `\\server\win11`.
2. Die Freigabe im Tab „TFTP & HTTP“ unter **Windows-Freigabe** eintragen.
3. Die Datei `wimboot` ins Root legen, am einfachsten mit **Herunterladen** im Tab „DHCP / PXE“.

Beim Booten startet Windows PE das Netzwerk, verbindet die Freigabe und startet `setup.exe` von dort. Fehlen Rechte, fragt es nach Benutzername und Passwort.

## Templates

Templates erzeugen fehlende Gerätedateien beim Abruf, etwa `SEP<MAC>.cnf.xml` für Cisco-Telefone. Eine Regel verbindet ein **Muster** wie `sep*.cnf.xml` mit einer Vorlagendatei.

Platzhalter in Vorlagen:

- `{{CLIENT_IP}}`, `{{SERVER_IP}}`, `{{FILENAME}}`
- `{{CLIENT_MAC}}` (`aa:bb:…`), `{{CLIENT_MAC_RAW}}` (`aabb…`), `{{CLIENT_MAC_UPPER}}` (`AABB…`)
- `{{TIMESTAMP}}` (RFC 3339), `{{DATE}}` (`JJJJ-MM-TT`)

Die MAC stammt aus der DHCP-Lease-Tabelle oder aus dem Dateinamen.

Das Profil `voip-provisioning` bringt zwei Beispiel-Templates mit: `templates/sep-default.cnf.xml` und `templates/default.cfg`. Fehlen sie im Root, legt tftp-NG sie beim Start an. Eigene Änderungen an den Dateien bleiben erhalten.

## DHCP und PXE

Es gibt zwei Betriebsarten:

- **ProxyDHCP (nur PXE)**: Der vorhandene DHCP-Server im Netz vergibt weiter die Adressen. tftp-NG liefert nur Bootserver und Bootdatei. Das ist die sichere Wahl in jedem bestehenden Netz.
- **Standard-DHCP**: tftp-NG vergibt selbst Adressen aus einem Pool. Nur in isolierten Netzen verwenden.

Der **Schutz** schaltet Standard-DHCP für die Sitzung auf ProxyDHCP um, wenn beim Start ein fremder DHCP-Server antwortet. Lässt sich das nicht prüfen, startet DHCP gar nicht.

Die Bootdatei hängt von der Architektur des Clients ab (Option 93): BIOS, UEFI x64 und UEFI ARM64 bekommen je eine eigene Datei. Meldet sich bereits iPXE (Option 77), bekommt es das Skript `boot.ipxe`. UEFI-HTTP-Boot-Clients erhalten eine HTTP-Adresse.

Die Tabelle **Leases & PXE-Clients** zeigt, wer wann welche Bootdatei bekommen hat.

Die Bootdateien von iPXE und `wimboot` liefert tftp-NG nicht mit. **Herunterladen** im Abschnitt „iPXE und wimboot“ holt feste Versionen von GitHub (iPXE 2.0.0, wimboot 2.9.0), prüft ihre SHA-256-Prüfsummen und legt sie unter den eingetragenen Namen ins Root. Es lädt nur fehlende Dateien. Was schon im Root liegt, etwa ein eigenes `bootaa64.efi` oder GRUB, ersetzt es nie. Zum Aktualisieren die alte Datei vorher löschen.

### ProxyDHCP über VLANs

Steht der Client in einem anderen VLAN als tftp-NG, erreicht sein DISCOVER-Broadcast tftp-NG nicht direkt. Ein eigener Relay-Modus ist trotzdem nicht nötig: Der DHCP-Relay des Routers schickt das DISCOVER an jede eingetragene Helper-Adresse und setzt dabei `giaddr`. tftp-NG trägt man als zweite Helper-Adresse neben dem vorhandenen DHCP-Server ein. Das Angebot geht an den Relay zurück, der es ins Client-VLAN weitergibt. Die anschließende Anfrage auf Port 4011 kommt bereits per Unicast und braucht keinen Relay.

Cisco IOS, Beispiel mit dem Client-VLAN 20, dem vorhandenen DHCP-Server 10.0.10.5 und tftp-NG auf 10.0.10.20:

```
interface Vlan20
 ip helper-address 10.0.10.5
 ip helper-address 10.0.10.20
```

MikroTik RouterOS, gleiche Adressen, der Router hat im VLAN 20 die Adresse 10.0.20.1:

```
/ip dhcp-relay
add name=relay-vlan20 interface=vlan20 local-address=10.0.20.1 dhcp-server=10.0.10.5,10.0.10.20 disabled=no
```

Ist der MikroTik selbst der DHCP-Server des VLANs, gibt es dort keinen Relay. Dann trägt man im DHCP-Server des Routers `next-server` und `boot-file-name` ein und lässt den ProxyDHCP von tftp-NG aus.

- Die Server-Adresse, die tftp-NG in seine Antworten schreibt (Option 54 und `siaddr`), muss aus dem Client-VLAN erreichbar sein. Auf Rechnern mit mehreren Netzwerkkarten tftp-NG deshalb an diese Adresse binden statt an `0.0.0.0`.
- Zwischen den VLANs müssen UDP 67, 4011 und 69, die TFTP-Datenports und bei HTTP-Boot der HTTP-Port offen sein.
- Standard-DHCP bedient nur ein Subnetz. Für Clients hinter einem Relay ProxyDHCP verwenden.

## Syslog

Der Syslog-Server empfängt Meldungen nach RFC 3164 und RFC 5424, standardmäßig auf UDP-Port 514. Filter nach Schweregrad, Quelle und Volltext grenzen die Liste ein. **Mitschnitt in Datei** schreibt alle Meldungen zusätzlich in eine Datei.

Erreicht die Datei die eingestellte Größe (Standard 64 MiB), beginnt eine neue. Die bisherige wird zu `<datei>.1`, ältere rücken nach `.2`, `.3` usw. Aufbewahrt werden so viele alte Dateien wie unter **aufbewahrte alte Dateien** eingestellt (Standard 5). Die älteste fällt danach weg. Der Platzbedarf bleibt so begrenzt, auch wenn ein Gerät das Netz mit Meldungen flutet. Mit `0` MiB wird nie rotiert, die Datei wächst dann unbegrenzt. In der Konfiguration heißen die Werte `rotate_mb` und `keep_files`.

## Diagnose und Sicherheit

Der **Selbsttest** prüft:

- Portkonflikte mit anderen Programmen
- fremde DHCP-Server im Netz, mit MAC und Hersteller
- einen TFTP-Test über Loopback
- die Windows-Firewall, mit dem passenden `netsh`-Befehl

Die **Sicherheits-Leitplanken** fassen zusammen, was offen ist: Schreibzugriff, Uploads, Client-Filter. Der **Client-Filter** lässt nur Adressen oder Netze (CIDR) aus der Liste zu, zum Beispiel `192.168.10.0/24`. Uploads per TFTP und HTTP sind auf 1 GiB je Datei begrenzt (`max_upload_mb` im Profil, `0` = unbegrenzt). Gegen Überlastung durch einzelne Hosts gelten feste Grenzen: höchstens 8 TFTP-Transfers und 32 HTTP-Verbindungen je Client-IP.

Der **Auto-Stopp** in der Kopfleiste beendet alle Dienste nach der gewählten Zeit. So bleibt kein Server versehentlich offen.

## Darstellung und Schrift

Unter **Einstellungen** lassen sich Design, Zoom und Sprache wählen, dazu zwei Schriften aus den installierten: **Schrift** für die Oberfläche und **Schrift für Daten** für Pfade, IPs, Logs und Syslog-Meldungen. In den Auswahllisten stehen festbreite Schriften in einer eigenen Gruppe, ein Suchfeld grenzt die Liste ein. „Eingebaut“ ist der Standard.

Zeichen, die der gewählten Schrift fehlen, ergänzt das System automatisch, zum Beispiel Chinesisch, Japanisch oder Koreanisch. Solche Ersatzzeichen sind aber nicht genau doppelt so breit wie lateinische. Für exakt bündige CJK-Texte deshalb als Datenschrift eine festbreite Schrift mit CJK-Zeichen wählen, etwa MS Gothic, NSimSun, Sarasa Mono oder Noto Sans Mono CJK. Japanische Schriften wie MS Gothic zeigen den Backslash als `¥`, Windows-Pfade erscheinen dann als `C:¥Users¥…`. Das ist eine Eigenheit der Schrift, der Pfad selbst ist unverändert.

In der Konfiguration heißen die Werte `font` und `mono_font` im Abschnitt `[ui]`. Ist eine Schrift nicht mehr installiert, nutzt tftp-NG die eingebaute.

## Kommandozeile

```
tftp-ng                         GUI
tftp-ng --headless              Dienste ohne GUI, bis Strg+C oder Auto-Stopp
tftp-ng --headless -p pxe-install -i 192.168.10.1 -r /srv/tftp --auto-shutdown 60
tftp-ng --probe                 Selbsttest; Exitcode 0 = OK, 1 = Warnungen, 2 = Fehler
tftp-ng --list-profiles         Profile auflisten
tftp-ng --list-interfaces       IPv4-Interfaces des Systems
tftp-ng --download-ipxe         iPXE-Bootdateien und wimboot ins Root laden
tftp-ng --lang de               Sprache: auto, de oder en
tftp-ng --help                  alle Optionen
```

## Fehlerbehebung

- **Port belegt**: Ein anderes Programm (etwa tftpd64 oder ein zweiter DHCP-Server) nutzt den Port. Der Selbsttest nennt ihn.
- **Clients bekommen keine Antwort**: Windows-Firewall prüfen; `--probe` zeigt den `netsh`-Befehl für die Freigabe.
- **Linux, Ports unter 1024**: Ports 67, 69 und 514 brauchen root oder `sudo setcap 'cap_net_bind_service=+ep' ./tftp-ng`. Syslog kann auch auf 1514 laufen.
- **Mehrere Netzwerkkarten**: Für DHCP ein bestimmtes Interface wählen, sonst muss tftp-NG die Serveradresse raten.
- **„Bad CPIO magic“ beim Windows-Boot**: Die VM bringt ein altes iPXE mit (QEMU, Proxmox unter BIOS). Echte PCs laden vorher das aktuelle iPXE von tftp-NG.
- **Ubuntu bricht mit „No space left on device“ ab**: Der Client hat zu wenig RAM für die ganze ISO.

## Links

- Projektseite: https://raytrunk.github.io/tftp-ng/de/
- Quellcode und Releases: https://github.com/RayTrunk/tftp-ng
- Ausführliche Anleitung: https://github.com/RayTrunk/tftp-ng/blob/main/README.de.md
- wimboot: https://ipxe.org/wimboot
- iPXE-Skripte: https://ipxe.org/scripting
