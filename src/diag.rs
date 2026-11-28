//! Netzwerk-Selbsttest (`--probe` / Diagnose-Tab):
//! Interface-Prüfung, Port-Konflikte, Rogue-DHCP-Scan, TFTP-Loopback, Firewall-Hinweise.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::config::{DhcpMode, Profile};
use crate::net::{self, MacAddr};
use crate::servers::dhcp::packet::{BOOTREQUEST, DhcpPacket, FLAG_BROADCAST, MessageType, opt};
use crate::servers::dhcp::{CLIENT_PORT, PXE_PORT, SERVER_PORT, broadcast_socket};
use crate::servers::human_bytes;
use crate::servers::tftp::client::{self, ClientOptions};
use crate::servers::tftp::transfer::TransferError;
use crate::servers::tftp::{TftpContext, TftpServer};
use crate::state::SharedState;
use crate::supervisor::{Proto, effective_server_ip};
use crate::vfs::Vfs;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Info => "INFO",
            Self::Warn => "WARNUNG",
            Self::Error => "FEHLER",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Check {
    pub level: Level,
    pub title: String,
    pub detail: String,
}

impl Check {
    fn new(level: Level, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            level,
            title: title.into(),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    pub fn worst(&self) -> Level {
        self.checks
            .iter()
            .map(|c| c.level)
            .max()
            .unwrap_or(Level::Ok)
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in &self.checks {
            writeln!(f, "[{:<7}] {}", c.level.symbol(), c.title)?;
            for line in c.detail.lines().filter(|l| !l.is_empty()) {
                writeln!(f, "          {line}")?;
            }
        }
        Ok(())
    }
}

/// Ergebnis eines Rogue-DHCP-Scans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DhcpOffer {
    pub server: Ipv4Addr,
    pub offered: Ipv4Addr,
    pub pxe: bool,
}

/// Beschreibt, um welches Gerät es sich bei einem DHCP-Server handelt (MAC und Hersteller).
/// Blockiert kurz für die ARP-Auflösung.
pub fn identify_dhcp_server(ip: Ipv4Addr) -> String {
    let ifaces = net::list_ipv4_interfaces().unwrap_or_default();
    let on_link = ifaces.iter().any(|i| !i.is_loopback && i.contains(ip));
    let mac = if on_link { net::resolve_mac(ip) } else { None };
    server_identity(on_link, mac)
}

fn server_identity(on_link: bool, mac: Option<MacAddr>) -> String {
    match (on_link, mac) {
        (_, Some(mac)) => match crate::oui::vendor(mac.0) {
            Some(vendor) => format!("MAC {mac}, Hersteller {vendor}"),
            None if mac.0[0] & 0x02 != 0 => {
                format!("MAC {mac}, lokal vergeben (z. B. VM oder Container)")
            }
            None => format!("MAC {mac}, Hersteller unbekannt"),
        },
        (true, None) => "MAC nicht ermittelbar".into(),
        (false, None) => "anderes Subnetz als dieser Rechner – typisch für einen Router, Repeater oder \
                          Access Point mit eigenem DHCP (oft Werkseinstellung); MAC nur per Paketmitschnitt sichtbar"
            .into(),
    }
}

/// Fremde DHCP-Server aus einer Scan-Antwortliste (eigene Adresse ausgenommen, ohne Duplikate).
pub fn foreign_dhcp_servers(offers: &[DhcpOffer], own: Ipv4Addr) -> Vec<Ipv4Addr> {
    let mut servers: Vec<Ipv4Addr> = offers
        .iter()
        .map(|o| o.server)
        .filter(|s| *s != own)
        .collect();
    servers.sort_unstable();
    servers.dedup();
    servers
}

/// Führt alle Prüfungen aus. `own_ports` sind die Ports, die tftp-NG gerade selbst hält.
pub async fn run_probe(profile: &Profile, own_ports: &[(Proto, u16)]) -> Report {
    let mut report = Report::default();
    report.checks.push(check_interface(profile));
    report.checks.extend(check_ports(profile, own_ports));
    report
        .checks
        .push(check_rogue_dhcp(profile, own_ports).await);
    report.checks.push(check_tftp_loopback().await);
    if profile.tftp.enabled && own_ports.contains(&(Proto::Udp, profile.tftp.port)) {
        report.checks.push(check_running_tftp(profile).await);
    }
    report.checks.push(
        tokio::task::spawn_blocking(check_firewall)
            .await
            .unwrap_or_else(|e| {
                Check::new(Level::Info, "Firewall-Prüfung nicht möglich", e.to_string())
            }),
    );
    report
}

fn check_interface(profile: &Profile) -> Check {
    let list = match net::list_ipv4_interfaces() {
        Ok(l) => l,
        Err(e) => {
            return Check::new(
                Level::Error,
                "Netzwerk-Interfaces nicht ermittelbar",
                e.to_string(),
            );
        }
    };
    let all: String = list.iter().map(|i| format!("{i}\n")).collect();
    if profile.interface.is_unspecified() {
        let level = if profile.dhcp.enabled {
            Level::Warn
        } else {
            Level::Ok
        };
        let hint = if profile.dhcp.enabled {
            format!(
                "DHCP nutzt {} als Server-Adresse – bei mehreren Netzwerkkarten ein Interface wählen.\n",
                effective_server_ip(profile)
            )
        } else {
            String::new()
        };
        return Check::new(
            level,
            "Dienste an alle Interfaces gebunden (0.0.0.0)",
            format!("{hint}{all}"),
        );
    }
    match list.iter().find(|i| i.addr == profile.interface) {
        Some(i) => Check::new(Level::Ok, format!("Interface {}", i.addr), i.to_string()),
        None => Check::new(
            Level::Error,
            format!("Interface-Adresse {} nicht vorhanden", profile.interface),
            format!("Verfügbare Interfaces:\n{all}"),
        ),
    }
}

fn check_ports(profile: &Profile, own: &[(Proto, u16)]) -> Vec<Check> {
    let mut wanted: Vec<(Proto, u16, &str)> = Vec::new();
    if profile.tftp.enabled {
        wanted.push((Proto::Udp, profile.tftp.port, "TFTP"));
    }
    if profile.syslog.enabled {
        wanted.push((Proto::Udp, profile.syslog.port, "Syslog"));
    }
    if profile.http.enabled {
        wanted.push((Proto::Tcp, profile.http.port, "HTTP"));
    }
    if profile.dhcp.enabled {
        wanted.push((Proto::Udp, SERVER_PORT, "DHCP"));
        if profile.dhcp.mode == DhcpMode::Proxy {
            wanted.push((Proto::Udp, PXE_PORT, "PXE (ProxyDHCP)"));
        }
    }
    let ip = IpAddr::V4(profile.interface);
    wanted
        .into_iter()
        .map(|(proto, port, name)| {
            let label = format!("{name} {}/{port}", if proto == Proto::Udp { "UDP" } else { "TCP" });
            if own.contains(&(proto, port)) {
                return Check::new(Level::Ok, format!("{label}: von tftp-NG belegt"), "");
            }
            let res = match proto {
                Proto::Udp => std::net::UdpSocket::bind(SocketAddr::new(ip, port)).map(drop),
                Proto::Tcp => std::net::TcpListener::bind(SocketAddr::new(ip, port)).map(drop),
            };
            match res {
                Ok(()) => Check::new(Level::Ok, format!("{label}: frei"), ""),
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => Check::new(
                    Level::Error,
                    format!("{label}: bereits von einem anderen Programm belegt"),
                    port_owner_hint(proto, port),
                ),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Check::new(
                    Level::Warn,
                    format!("{label}: keine Berechtigung"),
                    if cfg!(unix) {
                        "Ports unter 1024 benötigen Root oder CAP_NET_BIND_SERVICE:\n  sudo setcap 'cap_net_bind_service=+ep' ./tftp-ng".to_string()
                    } else {
                        e.to_string()
                    },
                ),
                Err(e) => Check::new(Level::Warn, format!("{label}: nicht prüfbar"), e.to_string()),
            }
        })
        .collect()
}

fn port_owner_hint(proto: Proto, port: u16) -> String {
    let p = if proto == Proto::Udp { "UDP" } else { "TCP" };
    if cfg!(windows) {
        format!("Prozess ermitteln: netstat -ano -p {p} | findstr :{port}")
    } else {
        format!("Prozess ermitteln: sudo ss -lunp 'sport = :{port}'  (bzw. -ltnp für {p})")
    }
}

/// Sendet ein DHCPDISCOVER (Broadcast) und sammelt alle OFFERs.
pub async fn scan_dhcp(
    bind_ip: Ipv4Addr,
    device: Option<&str>,
    wait: Duration,
) -> std::io::Result<Vec<DhcpOffer>> {
    let sock = broadcast_socket(bind_ip, CLIENT_PORT, device)?;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let seed = nanos ^ std::process::id().rotate_left(13);
    let xid = seed.wrapping_mul(2_654_435_761);
    // Lokal administrierte Zufalls-MAC, damit kein echter Client beeinflusst wird.
    let b = xid.to_be_bytes();
    let mac = MacAddr([0x02, 0x7f, b[0], b[1], b[2], b[3]]);
    let mut chaddr = [0u8; 16];
    chaddr[..6].copy_from_slice(&mac.0);
    let mut pkt = DhcpPacket {
        op: BOOTREQUEST,
        htype: 1,
        hlen: 6,
        hops: 0,
        xid,
        secs: 0,
        flags: FLAG_BROADCAST,
        ciaddr: Ipv4Addr::UNSPECIFIED,
        yiaddr: Ipv4Addr::UNSPECIFIED,
        siaddr: Ipv4Addr::UNSPECIFIED,
        giaddr: Ipv4Addr::UNSPECIFIED,
        chaddr,
        sname: String::new(),
        file: String::new(),
        options: Vec::new(),
    };
    pkt.set(opt::MESSAGE_TYPE, [MessageType::Discover as u8]);
    pkt.set(opt::PARAM_REQUEST, [1, 3, 6, 54, 66, 67]);
    pkt.set(opt::HOSTNAME, b"tftp-ng-probe".to_vec());

    let dest = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::BROADCAST, SERVER_PORT));
    sock.send_to(&pkt.encode(), dest).await?;

    let mut offers = Vec::new();
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; 1500];
    while let Ok(r) = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await {
        let Ok((n, src)) = r else { continue };
        let Ok(reply) = DhcpPacket::parse(&buf[..n]) else {
            continue;
        };
        if reply.xid != xid || reply.message_type() != Some(MessageType::Offer) {
            continue;
        }
        let server = reply.server_id().unwrap_or(match src.ip() {
            IpAddr::V4(v4) => v4,
            IpAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
        });
        let offer = DhcpOffer {
            server,
            offered: reply.yiaddr,
            pxe: reply
                .vendor_class()
                .is_some_and(|v| v.contains("PXEClient")),
        };
        if !offers.contains(&offer) {
            offers.push(offer);
        }
    }
    Ok(offers)
}

async fn check_rogue_dhcp(profile: &Profile, own: &[(Proto, u16)]) -> Check {
    // Ein Broadcast verlässt den Rechner nur über ein Interface – bei 0.0.0.0 daher
    // auf jedem Interface einzeln scannen.
    let all = net::list_ipv4_interfaces().unwrap_or_default();
    let targets: Vec<(Ipv4Addr, Option<String>)> = if profile.interface.is_unspecified() {
        let list: Vec<_> = all
            .iter()
            .filter(|i| !i.is_loopback)
            .map(|i| (i.addr, Some(i.name.clone())))
            .collect();
        if list.is_empty() {
            vec![(Ipv4Addr::UNSPECIFIED, None)]
        } else {
            list
        }
    } else {
        vec![(
            profile.interface,
            all.iter()
                .find(|i| i.addr == profile.interface)
                .map(|i| i.name.clone()),
        )]
    };
    let scans = futures_util::future::join_all(targets.iter().map(|(ip, dev)| async move {
        (
            *ip,
            scan_dhcp(*ip, dev.as_deref(), Duration::from_secs(3)).await,
        )
    }))
    .await;

    let mut offers: Vec<(Ipv4Addr, DhcpOffer)> = Vec::new();
    let mut errors = Vec::new();
    for (ip, result) in scans {
        match result {
            Ok(list) => offers.extend(list.into_iter().map(|o| (ip, o))),
            Err(e) => errors.push(format!("{ip}: {e}")),
        }
    }
    if errors.len() == targets.len() {
        return Check::new(
            Level::Warn,
            "Rogue-DHCP-Scan übersprungen",
            format!(
                "UDP-Port 68 nicht nutzbar ({}).\nMöglicherweise belegt der DHCP-Client des Systems den Port oder es fehlen Rechte.",
                errors.join("; ")
            ),
        );
    }
    let own_ip = effective_server_ip(profile);
    let we_serve = own.contains(&(Proto::Udp, SERVER_PORT));
    let foreign: Vec<&(Ipv4Addr, DhcpOffer)> = offers
        .iter()
        .filter(|(_, o)| !(we_serve && o.server == own_ip))
        .collect();
    if foreign.is_empty() {
        let level = if profile.dhcp.enabled && profile.dhcp.mode == DhcpMode::Proxy {
            Level::Warn
        } else {
            Level::Ok
        };
        let detail = if level == Level::Warn {
            "ProxyDHCP benötigt einen bestehenden DHCP-Server, der die IP-Adressen vergibt – keiner gefunden.\nGgf. auf Modus \"Full\" wechseln."
        } else {
            ""
        };
        return Check::new(level, "Kein fremder DHCP-Server im Netz gefunden", detail);
    }
    let servers: Vec<Ipv4Addr> = foreign.iter().map(|(_, o)| o.server).collect();
    let identities = tokio::task::spawn_blocking(move || {
        servers
            .into_iter()
            .map(identify_dhcp_server)
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    let list: String = foreign
        .iter()
        .enumerate()
        .map(|(i, (via, o))| {
            format!(
                "DHCP-Server {} bietet {} an{} (gesehen über {via})\n    {}\n",
                o.server,
                o.offered,
                if o.pxe { " (mit PXE)" } else { "" },
                identities.get(i).map_or("", String::as_str)
            )
        })
        .collect();
    let (level, title, hint) = match (profile.dhcp.enabled, profile.dhcp.mode) {
        (true, DhcpMode::Full) => (
            Level::Error,
            format!(
                "{} fremde(r) DHCP-Server aktiv – Konflikt mit eigenem DHCP!",
                foreign.len()
            ),
            "Im Modus \"Full\" würden zwei Server Adressen vergeben. ProxyDHCP-Modus verwenden.",
        ),
        (true, DhcpMode::Proxy) => (
            Level::Ok,
            format!(
                "Bestehender DHCP-Server gefunden ({}) – passend für ProxyDHCP",
                foreign.len()
            ),
            "",
        ),
        (false, _) => (
            Level::Info,
            format!("{} DHCP-Server im Netz aktiv", foreign.len()),
            "",
        ),
    };
    Check::new(level, title, format!("{list}{hint}"))
}

async fn check_tftp_loopback() -> Check {
    let result: Result<(usize, Duration), String> = async {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let data: Vec<u8> = (0..512 * 1024u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(dir.path().join("probe.bin"), &data).map_err(|e| e.to_string())?;
        let (vfs, _) = Vfs::new(dir.path(), &[], vec![]).map_err(|e| e.to_string())?;
        let ctx = TftpContext {
            cfg: crate::config::TftpConfig {
                timeout_secs: 1,
                ..Default::default()
            },
            vfs: std::sync::Arc::new(vfs),
            upload_dir: dir.path().join("uploads"),
            allow_overwrite: false,
            filter: Default::default(),
            state: SharedState::new(),
        };
        let server = TftpServer::bind("127.0.0.1:0".parse().unwrap(), ctx)
            .await
            .map_err(|e| e.to_string())?;
        let addr = server.local_addr().map_err(|e| e.to_string())?;
        let token = CancellationToken::new();
        tokio::spawn(server.run(token.clone()));
        let started = Instant::now();
        let opts = ClientOptions {
            blksize: Some(1428),
            windowsize: Some(16),
            tsize: true,
            ..Default::default()
        };
        let dl = client::download(addr, "probe.bin", &opts)
            .await
            .map_err(|e| e.to_string());
        token.cancel();
        let dl = dl?;
        if dl.data != data {
            return Err("übertragene Daten weichen ab".into());
        }
        Ok((data.len(), started.elapsed()))
    }
    .await;
    match result {
        Ok((len, t)) => Check::new(
            Level::Ok,
            "TFTP-Loopback-Test erfolgreich",
            format!(
                "{} mit blksize 1428 / windowsize 16 in {:.0} ms",
                human_bytes(len as u64),
                t.as_secs_f64() * 1000.0
            ),
        ),
        Err(e) => Check::new(Level::Error, "TFTP-Loopback-Test fehlgeschlagen", e),
    }
}

/// Prüft, ob der laufende TFTP-Dienst lokal antwortet (erwartet "File not found").
async fn check_running_tftp(profile: &Profile) -> Check {
    let ip = if profile.interface.is_unspecified() {
        Ipv4Addr::LOCALHOST
    } else {
        profile.interface
    };
    let addr = SocketAddr::V4(SocketAddrV4::new(ip, profile.tftp.port));
    let opts = ClientOptions {
        timeout: Duration::from_secs(1),
        retries: 1,
        ..Default::default()
    };
    match client::download(addr, "tftp-ng-probe-does-not-exist.bin", &opts).await {
        Err(TransferError::Peer { code: 1, .. }) | Ok(_) => Check::new(
            Level::Ok,
            format!("Laufender TFTP-Dienst antwortet auf {addr}"),
            "",
        ),
        Err(e) => Check::new(
            Level::Error,
            format!("Laufender TFTP-Dienst antwortet nicht auf {addr}"),
            e.to_string(),
        ),
    }
}

fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(windows)]
fn check_firewall() -> Check {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let script = format!(
        "$p=(Get-NetFirewallProfile | Where-Object {{$_.Enabled}}).Name -join ',';\
         $r=@(Get-NetFirewallApplicationFilter -Program '{}' -ErrorAction SilentlyContinue | Get-NetFirewallRule -ErrorAction SilentlyContinue | Where-Object {{$_.Enabled -eq 'True' -and $_.Direction -eq 'Inbound' -and $_.Action -eq 'Allow'}}).Count;\
         Write-Output \"$p|$r\"",
        exe.replace('\'', "''")
    );
    let Some(out) = run_cmd(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    ) else {
        return Check::new(
            Level::Info,
            "Windows-Firewall nicht prüfbar",
            "PowerShell nicht verfügbar",
        );
    };
    let (profiles, rules) = out.rsplit_once('|').unwrap_or((&out, "0"));
    let rules: u32 = rules.trim().parse().unwrap_or(0);
    let add_rule = format!(
        "Freigabe (als Administrator):\n  netsh advfirewall firewall add rule name=\"tftp-NG\" dir=in action=allow program=\"{exe}\" enable=yes"
    );
    if profiles.trim().is_empty() {
        Check::new(Level::Ok, "Windows-Firewall ist deaktiviert", "")
    } else if rules > 0 {
        Check::new(
            Level::Ok,
            format!("Windows-Firewall aktiv ({profiles}), Freigabe für tftp-NG vorhanden"),
            "",
        )
    } else {
        Check::new(
            Level::Warn,
            format!("Windows-Firewall aktiv ({profiles}) – keine Eingangsregel für tftp-NG"),
            format!(
                "Eingehende Anfragen an UDP 67/69/514/4011 und TCP (HTTP) werden blockiert.\n{add_rule}"
            ),
        )
    }
}

#[cfg(not(windows))]
fn check_firewall() -> Check {
    if let Some(out) = run_cmd("ufw", &["status"])
        && out.contains("Status: active")
    {
        return Check::new(
            Level::Warn,
            "ufw-Firewall aktiv",
            "Freigaben z. B.:\n  sudo ufw allow 69/udp\n  sudo ufw allow 67/udp\n  sudo ufw allow 4011/udp\n  sudo ufw allow 514/udp\n  sudo ufw allow 8080/tcp",
        );
    }
    if let Some(out) = run_cmd("firewall-cmd", &["--state"])
        && out.contains("running")
    {
        return Check::new(
            Level::Warn,
            "firewalld aktiv",
            "Freigaben z. B.:\n  sudo firewall-cmd --add-service=tftp --add-service=dhcp --add-port=4011/udp --add-port=514/udp --add-port=8080/tcp",
        );
    }
    Check::new(
        Level::Info,
        "Keine aktive ufw/firewalld-Firewall erkannt",
        "nftables/iptables-Regeln werden nicht ausgewertet.",
    )
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn loopback_check_passes() {
        let c = check_tftp_loopback().await;
        assert_eq!(c.level, Level::Ok, "{c:?}");
    }

    #[test]
    fn dhcp_server_identity_texts() {
        let tenda = MacAddr([0xb8, 0x3a, 0x08, 0xb8, 0xc9, 0xa0]);
        assert!(server_identity(true, Some(tenda)).contains("Hersteller Tenda"));
        let local = MacAddr([0x02, 0x7f, 1, 2, 3, 4]);
        assert!(server_identity(true, Some(local)).contains("lokal vergeben"));
        assert_eq!(server_identity(true, None), "MAC nicht ermittelbar");
        let off = server_identity(false, None);
        assert!(
            off.starts_with("anderes Subnetz") && !off.contains("  "),
            "{off}"
        );
    }

    #[test]
    fn foreign_servers_exclude_own_and_duplicates() {
        let offer = |s: [u8; 4]| DhcpOffer {
            server: Ipv4Addr::from(s),
            offered: Ipv4Addr::new(10, 0, 0, 50),
            pxe: false,
        };
        let own = Ipv4Addr::new(10, 0, 0, 1);
        let offers = [
            offer([10, 0, 0, 1]),
            offer([10, 0, 0, 254]),
            offer([10, 0, 0, 7]),
            offer([10, 0, 0, 254]),
        ];
        assert_eq!(
            foreign_dhcp_servers(&offers, own),
            vec![Ipv4Addr::new(10, 0, 0, 7), Ipv4Addr::new(10, 0, 0, 254)]
        );
        assert!(foreign_dhcp_servers(&[offer([10, 0, 0, 1])], own).is_empty());
    }

    #[test]
    fn port_conflict_detected() {
        let blocker = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut p = Profile::default();
        p.interface = Ipv4Addr::LOCALHOST;
        p.tftp.port = blocker.local_addr().unwrap().port();
        let checks = check_ports(&p, &[]);
        assert_eq!(checks[0].level, Level::Error, "{checks:?}");
        let checks = check_ports(&p, &[(Proto::Udp, p.tftp.port)]);
        assert_eq!(checks[0].level, Level::Ok);
    }

    #[test]
    fn report_formatting() {
        let r = Report {
            checks: vec![Check::new(Level::Warn, "Titel", "Zeile 1\nZeile 2")],
        };
        assert_eq!(r.worst(), Level::Warn);
        assert_eq!(
            r.to_string(),
            "[WARNUNG] Titel\n          Zeile 1\n          Zeile 2\n"
        );
    }
}
