# tftp-NG Help

## Quick start

1. Pick a **profile** at the top, for example `pxe-install` for network boot or `default` for plain TFTP.
2. Pick the **interface** the services listen on. `0.0.0.0` means all network cards. For DHCP, better pick a specific card.
3. Set the **root directory**. TFTP and HTTP serve their files from it.
4. Press **Start services**. Requests and transfers show up right away in the "Dashboard / Live log" tab.
5. **Save** stores your changes permanently in `tftp-ng.toml`.

Before the first use in an unfamiliar network, run the self-check in the "Diagnostics & Security" tab.

## Profiles and configuration file

All settings live in `tftp-ng.toml` next to the executable. With the installed version (setup) the file is in `%APPDATA%\tftp-NG` instead. The "Settings" tab shows the exact path. If the file is missing, tftp-NG creates it with five profiles:

- `default`: TFTP and HTTP, read-only
- `pxe-install`: network boot with ProxyDHCP and HTTP
- `voip-provisioning`: provision phones with device-specific templates
- `router-recovery`: flash firmware to routers and switches via TFTP
- `syslog-collector`: collect syslog messages on UDP 514 and write them to `syslog.log`

**Manage…** renames, copies and deletes profiles. Relative paths refer to the folder of the configuration file, so executable, configuration and root can live together on a USB stick.

Command-line values (`-p`, `-i`, `-r`, `--auto-shutdown`, `--lang`) apply to the session only. "Save" writes them only if you change the field yourself.

## Dashboard and live log

The dashboard shows active transfers, DHCP/PXE clients, syslog messages and the time left until auto-stop. Below it runs the log of all services.

- The service toggles hide individual services.
- **Search** filters by text, **Follow** always jumps to the newest line.
- **Export…** saves the log as a text file.

## TFTP

TFTP listens on UDP port 69 by default and is **read-only**. It supports `blksize`, `tsize`, `timeout` and `windowsize`. Paths outside the root directory are rejected.

- **Write (WRQ): allow**: clients may upload files, but only into the upload directory.
- Existing files are never overwritten unless you enable **overwrite**.
- The table at the bottom shows running and finished transfers with their progress.

## HTTP

HTTP serves the same files as TFTP, on TCP port 8080 by default. It supports `Range` requests and directory listings. iPXE and UEFI HTTP boot load large files such as kernel and initrd much faster over HTTP than over TFTP.

Uploads via PUT or POST can be enabled. They also land only in the upload directory.

## Mounting ISO images

ISO images are served directly, without extracting them. In the "TFTP & HTTP" tab, enter the path to the `.iso` and press **Add**.

- Contents: `/iso/<name>/…` via TFTP and HTTP
- The whole image: `/iso/<name>.iso`
- Supported: ISO9660, Joliet, Rock Ridge and UDF (Windows ISOs)

## Boot menu for ISOs

If the root has no `boot.ipxe` of your own, tftp-NG generates an iPXE menu from the mounted ISOs. Detected systems:

| System | Note |
|---|---|
| Debian Live, Kali, Clonezilla | loads the squashfs via HTTP |
| Ubuntu, Mint, Zorin | loads the whole ISO into RAM: needs about twice the ISO size in RAM |
| Arch Linux, SystemRescue, archiso | loads the root file system via HTTP |
| Fedora, RHEL, Alma, Rocky | live image, or installer with `inst.repo=` |
| Windows, WinPE | needs the file `wimboot` in the root |

Manjaro, Artix, Alpine and the Debian installer are not detected. Write your own `boot.ipxe` for them.

## Installing Windows over the network

The boot menu starts Windows PE with Setup from the ISO. Setup cannot fetch the actual installation files (`sources/install.wim`) via TFTP or HTTP, though.

1. Copy the contents of the Windows ISO to an SMB share, for example `\\server\win11`.
2. Enter the share under **Windows share** in the "TFTP & HTTP" tab.
3. Put the file `wimboot` into the root, most easily with **Download** in the "DHCP / PXE" tab.

At boot, Windows PE starts the network, connects the share and runs `setup.exe` from it. If access is denied, it asks for user name and password.

## Templates

Templates render missing device files on request, such as `SEP<MAC>.cnf.xml` for Cisco phones. A rule maps a **pattern** like `sep*.cnf.xml` to a template file.

Placeholders in templates:

- `{{CLIENT_IP}}`, `{{SERVER_IP}}`, `{{FILENAME}}`
- `{{CLIENT_MAC}}` (`aa:bb:…`), `{{CLIENT_MAC_RAW}}` (`aabb…`), `{{CLIENT_MAC_UPPER}}` (`AABB…`)
- `{{TIMESTAMP}}` (RFC 3339), `{{DATE}}` (`YYYY-MM-DD`)

The MAC comes from the DHCP lease table or is read from the file name.

The `voip-provisioning` profile comes with two sample templates: `templates/sep-default.cnf.xml` and `templates/default.cfg`. If they are missing from the root, tftp-NG creates them at start. Your own changes to the files are kept.

## DHCP and PXE

There are two modes:

- **ProxyDHCP (PXE only)**: the existing DHCP server keeps assigning addresses. tftp-NG only supplies boot server and boot file. This is the safe choice in any existing network.
- **Standard DHCP**: tftp-NG assigns addresses from its own pool. Use it in isolated networks only.

The **safeguard** switches standard DHCP to ProxyDHCP for the session if a foreign DHCP server answers at start. If that cannot be checked, DHCP does not start at all.

The boot file depends on the client architecture (option 93): BIOS, UEFI x64 and UEFI ARM64 each get their own file. A client that is already iPXE (option 77) gets the script `boot.ipxe`. UEFI HTTP boot clients get an HTTP address.

The **Leases & PXE clients** table shows who got which boot file and when.

tftp-NG does not ship the iPXE boot files and `wimboot`. **Download** in the "iPXE and wimboot" section fetches fixed versions from GitHub (iPXE 2.0.0, wimboot 2.9.0), checks their SHA-256 checksums and puts them into the root under the names entered above. It only fetches missing files. Anything already in the root, such as your own `bootaa64.efi` or GRUB, is never replaced. To update a file, delete the old one first.

### ProxyDHCP across VLANs

If the client sits in a different VLAN than tftp-NG, its DISCOVER broadcast never reaches tftp-NG directly. You still don't need a separate relay mode: the router's DHCP relay forwards the DISCOVER to every configured helper address and sets `giaddr`. Add tftp-NG as a second helper address next to the existing DHCP server. The offer goes back to the relay, which passes it on into the client VLAN. The following request on port 4011 already arrives as unicast and needs no relay.

Cisco IOS, example with client VLAN 20, the existing DHCP server at 10.0.10.5 and tftp-NG at 10.0.10.20:

```
interface Vlan20
 ip helper-address 10.0.10.5
 ip helper-address 10.0.10.20
```

MikroTik RouterOS, same addresses, the router has 10.0.20.1 in VLAN 20:

```
/ip dhcp-relay
add name=relay-vlan20 interface=vlan20 local-address=10.0.20.1 dhcp-server=10.0.10.5,10.0.10.20 disabled=no
```

If the MikroTik itself is the DHCP server for the VLAN, there is no relay. In that case set `next-server` and `boot-file-name` in the router's DHCP server and leave tftp-NG's ProxyDHCP off.

- The server address tftp-NG puts into its replies (option 54 and `siaddr`) must be reachable from the client VLAN. On machines with several network adapters, bind tftp-NG to that address instead of `0.0.0.0`.
- Between the VLANs, UDP 67, 4011 and 69, the TFTP data ports and, for HTTP boot, the HTTP port must be open.
- Standard DHCP serves a single subnet only. For clients behind a relay, use ProxyDHCP.

## Syslog

The syslog server receives messages per RFC 3164 and RFC 5424, on UDP port 514 by default. Filters by severity, source and full text narrow the list. **Record to file** additionally writes all messages to a file.

When the file reaches the configured size (64 MiB by default), a new one is started. The previous file becomes `<file>.1`, older ones move on to `.2`, `.3` and so on. As many old files are kept as set under **old files kept** (5 by default); the oldest is then dropped. This keeps disk usage bounded even if a device floods the network with messages. With `0` MiB the file is never rotated and grows without limit. In the configuration the values are called `rotate_mb` and `keep_files`.

## Diagnostics and security

The **self-check** tests:

- port conflicts with other programs
- foreign DHCP servers on the network, with MAC and vendor
- a TFTP test over loopback
- the Windows Firewall, with the matching `netsh` command

The **safeguards** summarize what is open: writes, uploads, client filter. The **client filter** admits only the addresses or networks (CIDR) on its list, for example `192.168.10.0/24`. Uploads over TFTP and HTTP are limited to 1 GiB per file (`max_upload_mb` in the profile, `0` = unlimited). Fixed limits protect against overload by a single host: at most 8 TFTP transfers and 32 HTTP connections per client IP.

**Auto-stop** in the top bar stops all services after the chosen time, so no server stays open by accident.

## Appearance and fonts

Under **Settings** you choose the theme, zoom and language, plus two of your installed fonts: **Font** for the interface and **Data font** for paths, IPs, logs and syslog messages. In the lists, monospace fonts form their own group, and a search field narrows the list. "Built-in" is the default.

Characters the chosen font lacks are filled in by the system automatically, for example Chinese, Japanese or Korean. These substitute glyphs are not exactly twice as wide as Latin ones, though. For exactly aligned CJK text, choose a monospace font with CJK glyphs as the data font, such as MS Gothic, NSimSun, Sarasa Mono or Noto Sans Mono CJK. Japanese fonts like MS Gothic show the backslash as `¥`, so Windows paths appear as `C:¥Users¥…`. That is how the font draws it; the path itself is unchanged.

In the configuration the values are called `font` and `mono_font` in the `[ui]` section. If a font is no longer installed, tftp-NG uses the built-in one.

## Command line

```
tftp-ng                         GUI
tftp-ng --headless              services without GUI, until Ctrl+C or auto-stop
tftp-ng --headless -p pxe-install -i 192.168.10.1 -r /srv/tftp --auto-shutdown 60
tftp-ng --probe                 self-check; exit code 0 = OK, 1 = warnings, 2 = errors
tftp-ng --list-profiles         list profiles
tftp-ng --list-interfaces       the system's IPv4 interfaces
tftp-ng --download-ipxe         download the iPXE boot files and wimboot into the root
tftp-ng --lang en               language: auto, de or en
tftp-ng --help                  all options
```

## Troubleshooting

- **Port in use**: another program (such as tftpd64 or a second DHCP server) uses the port. The self-check names it.
- **Clients get no answer**: check the Windows Firewall; `--probe` prints the `netsh` command that opens it.
- **Linux, ports below 1024**: ports 67, 69 and 514 need root or `sudo setcap 'cap_net_bind_service=+ep' ./tftp-ng`. Syslog can also run on 1514.
- **Several network cards**: pick a specific interface for DHCP, otherwise tftp-NG has to guess the server address.
- **"Bad CPIO magic" when booting Windows**: the VM ships an old iPXE (QEMU, Proxmox under BIOS). Real PCs first load the current iPXE from tftp-NG.
- **Ubuntu stops with "No space left on device"**: the client has too little RAM for the whole ISO.

## Links

- Project page: https://raytrunk.github.io/tftp-ng/
- Source code and releases: https://github.com/RayTrunk/tftp-ng
- Full guide: https://github.com/RayTrunk/tftp-ng/blob/main/README.md
- wimboot: https://ipxe.org/wimboot
- iPXE scripting: https://ipxe.org/scripting
