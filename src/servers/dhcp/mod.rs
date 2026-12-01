//! Leichtgewichtiger DHCP- und ProxyDHCP-Server mit PXE/UEFI-Fokus.
//!
//! * **Full**: vergibt Adressen aus dem Pool und liefert Option 66/67 bzw. siaddr/file.
//! * **Proxy**: beantwortet nur PXE-/HTTP-Boot-Clients (Option 60) ohne Adressvergabe –
//!   auf Port 67 (Broadcast-OFFER) und 4011 (PXE-REQUEST). Ideal neben einem
//!   bestehenden Firmen-DHCP.

pub mod packet;

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::config::{DhcpConfig, DhcpMode};
use crate::net::MacAddr;
use crate::state::{SharedState, lock};
use packet::{BootDecision, DhcpPacket, FLAG_BROADCAST, MessageType, choose_boot, opt};

pub const SERVER_PORT: u16 = 67;
pub const CLIENT_PORT: u16 = 68;
pub const PXE_PORT: u16 = 4011;

/// Wie lange ein OFFER reserviert bleibt, bis der Client ein REQUEST schickt.
const OFFER_HOLD: Duration = Duration::from_secs(60);
/// Per DECLINE gemeldete (belegte) Adressen werden so lange nicht vergeben.
const DECLINE_HOLD: Duration = Duration::from_secs(600);

#[derive(Debug, Clone)]
pub struct DhcpContext {
    pub cfg: DhcpConfig,
    /// Eigene Adresse (Option 54 / Standard für next-server).
    pub server_ip: Ipv4Addr,
    /// Konfigurierte Bind-Adresse (`0.0.0.0` = alle Interfaces).
    pub bind_ip: Ipv4Addr,
    /// Interface-Name für `SO_BINDTODEVICE` (nur Linux relevant).
    pub device: Option<String>,
    /// Basis-URL des HTTP-Servers für UEFI-HTTP-Boot, z. B. `http://10.0.0.1:8080`.
    pub http_base: Option<String>,
    pub state: Arc<SharedState>,
}

impl DhcpContext {
    fn next_server(&self) -> Ipv4Addr {
        self.cfg.next_server.unwrap_or(self.server_ip)
    }
}

/// UDP-Socket mit Broadcast-Recht. Unter Linux wird auf `0.0.0.0` gebunden und per
/// `SO_BINDTODEVICE` auf das Interface beschränkt (sonst kämen keine Broadcasts an);
/// unter Windows empfängt ein an die Interface-Adresse gebundener Socket Broadcasts.
pub fn broadcast_socket(ip: Ipv4Addr, port: u16, device: Option<&str>) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_broadcast(true)?;
    s.set_nonblocking(true)?;
    #[cfg(not(windows))]
    s.set_reuse_address(true)?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let ip = match device {
        Some(dev) if !ip.is_unspecified() => {
            s.bind_device(Some(dev.as_bytes()))?;
            Ipv4Addr::UNSPECIFIED
        }
        _ => ip,
    };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = device;
    s.bind(&SocketAddr::V4(SocketAddrV4::new(ip, port)).into())?;
    UdpSocket::from_std(s.into())
}

// ---------------------------------------------------------------------------
// Lease-Pool
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Lease {
    ip: Ipv4Addr,
    expires: Instant,
    bound: bool,
}

#[derive(Debug)]
pub struct LeasePool {
    start: u32,
    size: u32,
    server: Ipv4Addr,
    by_mac: HashMap<MacAddr, Lease>,
    /// Umkehrindex zu `by_mac`: Wer hält welche Adresse? Hält `is_free_for` bei O(1).
    by_ip: HashMap<Ipv4Addr, MacAddr>,
    /// Nur Adressen aus dem Pool, daher höchstens `size` Einträge.
    declined: HashMap<Ipv4Addr, Instant>,
}

impl LeasePool {
    pub fn new(start: Ipv4Addr, size: u16, server: Ipv4Addr) -> Self {
        Self {
            start: u32::from(start),
            size: u32::from(size),
            server,
            by_mac: HashMap::new(),
            by_ip: HashMap::new(),
            declined: HashMap::new(),
        }
    }

    fn in_pool(&self, ip: Ipv4Addr) -> bool {
        let v = u32::from(ip);
        v >= self.start && v < self.start.saturating_add(self.size)
    }

    fn purge(&mut self, now: Instant) {
        let by_ip = &mut self.by_ip;
        self.by_mac.retain(|_, l| {
            let keep = l.expires > now;
            if !keep {
                by_ip.remove(&l.ip);
            }
            keep
        });
        self.declined.retain(|_, t| *t > now);
    }

    fn insert(&mut self, mac: MacAddr, lease: Lease) {
        self.remove(mac);
        self.by_ip.insert(lease.ip, mac);
        self.by_mac.insert(mac, lease);
    }

    fn remove(&mut self, mac: MacAddr) -> Option<Lease> {
        let old = self.by_mac.remove(&mac)?;
        if self.by_ip.get(&old.ip) == Some(&mac) {
            self.by_ip.remove(&old.ip);
        }
        Some(old)
    }

    fn is_free_for(&self, ip: Ipv4Addr, mac: MacAddr) -> bool {
        self.in_pool(ip)
            && ip != self.server
            && !self.declined.contains_key(&ip)
            && self.by_ip.get(&ip).is_none_or(|m| *m == mac)
    }

    /// Alle Adressen vergeben, reserviert oder gesperrt: Die Suche kann entfallen.
    fn is_full(&self) -> bool {
        let usable = self.size - u32::from(self.in_pool(self.server));
        (self.by_ip.len() + self.declined.len()) as u32 >= usable
    }

    /// Reserviert eine Adresse für ein OFFER (bevorzugt bestehende Lease bzw. Wunsch-IP).
    pub fn offer(
        &mut self,
        mac: MacAddr,
        requested: Option<Ipv4Addr>,
        now: Instant,
    ) -> Option<Ipv4Addr> {
        self.purge(now);
        if let Some(l) = self.by_mac.get_mut(&mac) {
            if !l.bound {
                l.expires = now + OFFER_HOLD;
            }
            return Some(l.ip);
        }
        if self.is_full() {
            return None;
        }
        let ip = requested
            .filter(|ip| self.is_free_for(*ip, mac))
            .or_else(|| {
                (0..self.size)
                    .map(|i| Ipv4Addr::from(self.start + i))
                    .find(|ip| self.is_free_for(*ip, mac))
            })?;
        self.insert(
            mac,
            Lease {
                ip,
                expires: now + OFFER_HOLD,
                bound: false,
            },
        );
        Some(ip)
    }

    /// Bestätigt eine Lease (REQUEST). `false` = Adresse nicht vergebbar → NAK.
    pub fn commit(&mut self, mac: MacAddr, ip: Ipv4Addr, lease: Duration, now: Instant) -> bool {
        self.purge(now);
        if !self.is_free_for(ip, mac) {
            return false;
        }
        self.insert(
            mac,
            Lease {
                ip,
                expires: now + lease,
                bound: true,
            },
        );
        true
    }

    /// Verwirft eine nur angebotene (nicht gebundene) Reservierung.
    pub fn drop_offer(&mut self, mac: MacAddr) {
        if self.by_mac.get(&mac).is_some_and(|l| !l.bound) {
            self.remove(mac);
        }
    }

    /// Gibt die Lease frei – nur, wenn `ip` (ciaddr) wirklich die Adresse dieser MAC ist.
    pub fn release(&mut self, mac: MacAddr, ip: Ipv4Addr) -> bool {
        if self.by_mac.get(&mac).is_some_and(|l| l.ip == ip) {
            self.remove(mac);
            true
        } else {
            false
        }
    }

    /// Client meldet seine Adresse als belegt. Wirkt nur für eine Adresse aus dem Pool, die
    /// gerade genau dieser MAC angeboten bzw. zugeteilt ist – sonst könnte ein Absender mit
    /// gefälschten DECLINEs den ganzen Pool sperren.
    pub fn decline(&mut self, mac: MacAddr, ip: Ipv4Addr, now: Instant) -> bool {
        if !self.in_pool(ip) || self.by_ip.get(&ip) != Some(&mac) {
            return false;
        }
        self.remove(mac);
        self.declined.insert(ip, now + DECLINE_HOLD);
        true
    }
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

pub struct DhcpServer {
    main: UdpSocket,
    pxe: Option<UdpSocket>,
    ctx: Arc<DhcpContext>,
    pool: Mutex<LeasePool>,
}

impl DhcpServer {
    pub fn bind(ctx: DhcpContext) -> io::Result<Self> {
        let main = broadcast_socket(ctx.bind_ip, SERVER_PORT, ctx.device.as_deref())?;
        let pxe = match ctx.cfg.mode {
            DhcpMode::Proxy => Some(broadcast_socket(
                ctx.bind_ip,
                PXE_PORT,
                ctx.device.as_deref(),
            )?),
            DhcpMode::Full => None,
        };
        let pool = LeasePool::new(ctx.cfg.pool_start, ctx.cfg.pool_size, ctx.server_ip);
        Ok(Self {
            main,
            pxe,
            ctx: Arc::new(ctx),
            pool: Mutex::new(pool),
        })
    }

    pub fn describe(&self) -> String {
        let mode = match self.ctx.cfg.mode {
            DhcpMode::Full => "DHCP",
            DhcpMode::Proxy => "ProxyDHCP",
        };
        let ports = if self.pxe.is_some() { "67+4011" } else { "67" };
        format!(
            "udp://{}:{ports} ({mode}, Server {})",
            self.ctx.bind_ip, self.ctx.server_ip
        )
    }

    pub async fn run(self, token: CancellationToken) {
        let mut buf_main = vec![0u8; 1500];
        let mut buf_pxe = vec![0u8; 1500];
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                r = self.main.recv_from(&mut buf_main) => match r {
                    Ok((n, src)) => self.handle(&buf_main[..n], src, false).await,
                    Err(e) => recv_error(e).await,
                },
                r = recv_opt(self.pxe.as_ref(), &mut buf_pxe) => match r {
                    Ok((n, src)) => self.handle(&buf_pxe[..n], src, true).await,
                    Err(e) => recv_error(e).await,
                },
            }
        }
        info!(target: "dhcp", "{}", crate::tr!("DHCP-Server gestoppt", "DHCP server stopped"));
    }

    async fn handle(&self, raw: &[u8], src: SocketAddr, from_pxe_port: bool) {
        let pkt = match DhcpPacket::parse(raw) {
            Ok(p) if p.op == packet::BOOTREQUEST => p,
            Ok(_) => return,
            Err(e) => {
                debug!(target: "dhcp", "{}", crate::trf!("Ungültiges Paket von {src}: {e}", "Invalid packet from {src}: {e}"));
                return;
            }
        };
        let Some(msg) = pkt.message_type() else {
            return;
        };
        // Antworten gehen an giaddr: nur echte Unicast-Adressen eines Relays zulassen, sonst
        // ließe sich der Server als Reflektor (Broadcast, Multicast, Loopback) missbrauchen.
        if !acceptable_giaddr(pkt.giaddr) {
            debug!(target: "dhcp", "{}", crate::trf!(
                "Paket von {src} mit ungültigem giaddr {} verworfen",
                "Packet from {src} with invalid giaddr {} dropped",
                pkt.giaddr
            ));
            return;
        }
        let mac = pkt.mac();
        let netboot = pkt.is_netboot_client();
        let decision =
            netboot.then(|| choose_boot(&pkt, &self.ctx.cfg.boot, self.ctx.http_base.as_deref()));

        self.ctx.state.clients.upsert(mac, |r| {
            r.last_message = msg.label().to_string();
            r.hostname = pkt.hostname().or(r.hostname.take());
            r.vendor_class = pkt.vendor_class().or(r.vendor_class.take());
            if let Some(a) = pkt.arch() {
                r.arch = Some(a.to_string());
            }
            r.ipxe |= pkt.is_ipxe();
            if let Some(d) = &decision {
                r.bootfile = Some(d.bootfile.clone());
            }
            r.proxy = self.ctx.cfg.mode == DhcpMode::Proxy;
        });

        let reply = match self.ctx.cfg.mode {
            DhcpMode::Full => self.handle_full(&pkt, msg, mac, decision.as_ref()),
            DhcpMode::Proxy => self.handle_proxy(&pkt, msg, from_pxe_port, decision.as_ref()),
        };
        let Some(reply) = reply else {
            debug!(
                target: "dhcp",
                "{}",
                crate::trf!(
                    "{} von {mac} ({src}{}, Server-ID {:?}, Netboot: {netboot}) ignoriert",
                    "{} from {mac} ({src}{}, server ID {:?}, netboot: {netboot}) ignored",
                    msg.label(),
                    if from_pxe_port { ", Port 4011" } else { "" },
                    pkt.server_id()
                )
            );
            return;
        };
        let reply_type = reply.message_type().unwrap_or(MessageType::Ack);
        let dest = destination(&pkt, reply_type, src, from_pxe_port);
        let sock = if from_pxe_port {
            self.pxe.as_ref().unwrap_or(&self.main)
        } else {
            &self.main
        };

        let arch = pkt
            .arch()
            .map(|a| a.to_string())
            .unwrap_or_else(|| "-".into());
        info!(
            target: "dhcp",
            "{}",
            crate::trf!(
                "{} von {mac} ({arch}{}) → {} {}{}",
                "{} from {mac} ({arch}{}) → {} {}{}",
                msg.label(),
                if pkt.is_ipxe() { ", iPXE" } else { "" },
                reply_type.label(),
                if reply.yiaddr.is_unspecified() { String::new() } else { format!("{} ", reply.yiaddr) },
                decision.as_ref().map(|d| format!("Bootfile {}", d.bootfile)).unwrap_or_default()
            )
        );
        if let Err(e) = sock.send_to(&reply.encode(), dest).await {
            warn!(target: "dhcp", "{}", crate::trf!("Antwort an {dest} fehlgeschlagen: {e}", "Reply to {dest} failed: {e}"));
        }
    }

    fn handle_full(
        &self,
        pkt: &DhcpPacket,
        msg: MessageType,
        mac: MacAddr,
        boot: Option<&BootDecision>,
    ) -> Option<DhcpPacket> {
        let cfg = &self.ctx.cfg;
        let server = self.ctx.server_ip;
        let lease = Duration::from_secs(u64::from(cfg.lease_secs.max(60)));
        let now = Instant::now();
        match msg {
            MessageType::Discover => {
                let Some(ip) = lock(&self.pool).offer(mac, pkt.requested_ip(), now) else {
                    warn!(target: "dhcp", "{}", crate::trf!("DISCOVER von {mac}: IP-Pool erschöpft", "DISCOVER from {mac}: IP pool exhausted"));
                    return None;
                };
                let mut r = pkt.reply(MessageType::Offer, server);
                r.yiaddr = ip;
                self.add_lease_options(&mut r, boot);
                Some(r)
            }
            MessageType::Request => {
                if let Some(sid) = pkt.server_id()
                    && sid != server
                {
                    // Client hat sich für einen anderen Server entschieden.
                    lock(&self.pool).drop_offer(mac);
                    return None;
                }
                let ip = pkt
                    .requested_ip()
                    .or((!pkt.ciaddr.is_unspecified()).then_some(pkt.ciaddr))?;
                if lock(&self.pool).commit(mac, ip, lease, now) {
                    self.ctx.state.clients.upsert(mac, |r| {
                        r.ip = Some(ip);
                        r.lease_expires = Some(SystemTime::now() + lease);
                    });
                    let mut r = pkt.reply(MessageType::Ack, server);
                    r.yiaddr = ip;
                    r.ciaddr = pkt.ciaddr;
                    self.add_lease_options(&mut r, boot);
                    Some(r)
                } else if pkt.server_id() == Some(server) || self.in_subnet(ip) {
                    let mut r = pkt.reply(MessageType::Nak, server);
                    r.flags |= FLAG_BROADCAST;
                    Some(r)
                } else {
                    None
                }
            }
            // RELEASE und DECLINE gelten nur, wenn sie an uns gerichtet sind (Option 54).
            MessageType::Release if pkt.server_id() == Some(server) => {
                if lock(&self.pool).release(mac, pkt.ciaddr) {
                    self.ctx
                        .state
                        .clients
                        .upsert(mac, |r| r.lease_expires = None);
                }
                None
            }
            MessageType::Decline if pkt.server_id() == Some(server) => {
                if let Some(ip) = pkt.requested_ip()
                    && lock(&self.pool).decline(mac, ip, now)
                {
                    warn!(target: "dhcp", "{}", crate::trf!("{mac} meldet {ip} als belegt (DECLINE)", "{mac} reports {ip} as in use (DECLINE)"));
                }
                None
            }
            MessageType::Inform => {
                let mut r = pkt.reply(MessageType::Ack, server);
                r.ciaddr = pkt.ciaddr;
                self.add_network_options(&mut r);
                if let Some(b) = boot {
                    self.add_boot(&mut r, b, false);
                }
                Some(r)
            }
            _ => None,
        }
    }

    fn handle_proxy(
        &self,
        pkt: &DhcpPacket,
        msg: MessageType,
        from_pxe_port: bool,
        boot: Option<&BootDecision>,
    ) -> Option<DhcpPacket> {
        // ProxyDHCP antwortet ausschließlich Netboot-Clients.
        let boot = boot?;
        let server = self.ctx.server_ip;
        let reply_type = match (msg, from_pxe_port) {
            (MessageType::Discover, false) => MessageType::Offer,
            (MessageType::Request | MessageType::Inform, true) => MessageType::Ack,
            // Manche ROMs schicken das PXE-REQUEST als Broadcast an Port 67.
            (MessageType::Request, false) if pkt.server_id() == Some(server) => MessageType::Ack,
            _ => return None,
        };
        let mut r = pkt.reply(reply_type, server);
        if let Some(guid) = pkt.get(opt::CLIENT_GUID) {
            r.set(opt::CLIENT_GUID, guid.to_vec());
        }
        self.add_boot(&mut r, boot, true);
        Some(r)
    }

    fn in_subnet(&self, ip: Ipv4Addr) -> bool {
        let mask = u32::from(self.ctx.cfg.subnet_mask);
        u32::from(ip) & mask == u32::from(self.ctx.cfg.pool_start) & mask
    }

    fn add_network_options(&self, r: &mut DhcpPacket) {
        let cfg = &self.ctx.cfg;
        r.set(opt::SUBNET_MASK, cfg.subnet_mask.octets());
        if let Some(gw) = cfg.gateway {
            r.set(opt::ROUTER, gw.octets());
        }
        if !cfg.dns.is_empty() {
            r.set(
                opt::DNS,
                cfg.dns.iter().flat_map(|d| d.octets()).collect::<Vec<u8>>(),
            );
        }
        // Option 66 auch für Nicht-PXE-Geräte (VoIP-Telefone holen damit ihre Konfiguration).
        r.set(
            opt::TFTP_SERVER,
            self.ctx.next_server().to_string().into_bytes(),
        );
    }

    fn add_lease_options(&self, r: &mut DhcpPacket, boot: Option<&BootDecision>) {
        let secs = self.ctx.cfg.lease_secs.max(60);
        r.set(opt::LEASE_TIME, secs.to_be_bytes());
        r.set(opt::RENEWAL_TIME, (secs / 2).to_be_bytes());
        r.set(opt::REBINDING_TIME, (secs / 8 * 7).to_be_bytes());
        self.add_network_options(r);
        if let Some(b) = boot {
            self.add_boot(r, b, false);
        }
    }

    fn add_boot(&self, r: &mut DhcpPacket, boot: &BootDecision, proxy: bool) {
        let next = self.ctx.next_server();
        r.siaddr = next;
        if boot.bootfile.len() < 128 {
            r.file = boot.bootfile.clone();
        }
        r.set(opt::TFTP_SERVER, next.to_string().into_bytes());
        r.set(opt::BOOTFILE, boot.bootfile.clone().into_bytes());
        if boot.http {
            // UEFI-HTTP-Boot verlangt die Vendor-Class "HTTPClient" in der Antwort.
            r.set(opt::VENDOR_CLASS, b"HTTPClient".to_vec());
        } else {
            r.set(opt::VENDOR_CLASS, b"PXEClient".to_vec());
            if proxy {
                // PXE_DISCOVERY_CONTROL = 8: Bootfile aus diesem Angebot laden,
                // keine Boot-Server-Discovery und kein Menü.
                r.set(opt::VENDOR_SPECIFIC, vec![6, 1, 8, 255]);
            }
        }
    }
}

async fn recv_opt(sock: Option<&UdpSocket>, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
    match sock {
        Some(s) => s.recv_from(buf).await,
        None => std::future::pending().await,
    }
}

async fn recv_error(e: io::Error) {
    if e.kind() != io::ErrorKind::ConnectionReset {
        warn!(target: "dhcp", "{}", crate::trf!("Empfangsfehler: {e}", "Receive error: {e}"));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `giaddr` ist leer (kein Relay) oder eine gewöhnliche Unicast-Adresse.
fn acceptable_giaddr(g: Ipv4Addr) -> bool {
    g.is_unspecified()
        || !(g.is_broadcast() || g.is_multicast() || g.is_loopback() || g.octets()[0] == 0)
}

/// Zieladresse nach RFC 2131 §4.1 (Relay → giaddr, gebundener Client → ciaddr, sonst Broadcast).
fn destination(
    pkt: &DhcpPacket,
    reply: MessageType,
    src: SocketAddr,
    from_pxe_port: bool,
) -> SocketAddr {
    if from_pxe_port {
        return src;
    }
    if !pkt.giaddr.is_unspecified() {
        return SocketAddr::V4(SocketAddrV4::new(pkt.giaddr, SERVER_PORT));
    }
    if !pkt.ciaddr.is_unspecified() && reply != MessageType::Nak {
        return SocketAddr::V4(SocketAddrV4::new(pkt.ciaddr, CLIENT_PORT));
    }
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::BROADCAST, CLIENT_PORT))
}

#[cfg(test)]
mod tests {
    use super::packet::tests::discover;
    use super::*;

    fn mac(n: u8) -> MacAddr {
        MacAddr([0, 0, 0, 0, 0, n])
    }

    #[test]
    fn pool_offers_commits_and_reuses() {
        let now = Instant::now();
        let mut pool = LeasePool::new(Ipv4Addr::new(10, 0, 0, 10), 3, Ipv4Addr::new(10, 0, 0, 11));
        let a = pool.offer(mac(1), None, now).unwrap();
        assert_eq!(a, Ipv4Addr::new(10, 0, 0, 10));
        // Server-IP wird übersprungen.
        let b = pool.offer(mac(2), None, now).unwrap();
        assert_eq!(b, Ipv4Addr::new(10, 0, 0, 12));
        assert_eq!(pool.offer(mac(3), None, now), None, "Pool voll");
        assert_eq!(
            pool.offer(mac(1), None, now),
            Some(a),
            "gleiche MAC → gleiche IP"
        );

        assert!(pool.commit(mac(1), a, Duration::from_secs(3600), now));
        assert!(
            !pool.commit(mac(3), a, Duration::from_secs(3600), now),
            "fremde Lease"
        );
        assert!(
            !pool.commit(
                mac(3),
                Ipv4Addr::new(10, 0, 0, 99),
                Duration::from_secs(3600),
                now
            ),
            "außerhalb"
        );

        // Nicht bestätigte Angebote verfallen.
        let later = now + OFFER_HOLD + Duration::from_secs(1);
        assert_eq!(pool.offer(mac(3), None, later), Some(b));
    }

    #[test]
    fn pool_honours_requested_ip_and_decline() {
        let now = Instant::now();
        let mut pool = LeasePool::new(Ipv4Addr::new(10, 0, 0, 10), 10, Ipv4Addr::new(10, 0, 0, 1));
        assert_eq!(
            pool.offer(mac(1), Some(Ipv4Addr::new(10, 0, 0, 15)), now),
            Some(Ipv4Addr::new(10, 0, 0, 15))
        );
        pool.decline(mac(1), Ipv4Addr::new(10, 0, 0, 15), now);
        assert_eq!(
            pool.offer(mac(2), Some(Ipv4Addr::new(10, 0, 0, 15)), now),
            Some(Ipv4Addr::new(10, 0, 0, 10))
        );
    }

    #[test]
    fn spoofed_decline_and_release_have_no_effect() {
        let now = Instant::now();
        let mut pool = LeasePool::new(Ipv4Addr::new(10, 0, 0, 10), 4, Ipv4Addr::new(10, 0, 0, 1));
        let a = pool.offer(mac(1), None, now).unwrap();
        assert!(pool.commit(mac(1), a, Duration::from_secs(3600), now));

        // Fremde MAC sperrt weder die Adresse von mac(1) noch freie oder poolfremde Adressen.
        assert!(!pool.decline(mac(9), a, now));
        assert!(!pool.decline(mac(9), Ipv4Addr::new(10, 0, 0, 11), now));
        assert!(!pool.decline(mac(9), Ipv4Addr::new(192, 168, 1, 1), now));
        assert!(pool.declined.is_empty());
        // RELEASE nur mit der passenden Adresse.
        assert!(!pool.release(mac(1), Ipv4Addr::new(10, 0, 0, 99)));
        assert_eq!(pool.offer(mac(1), None, now), Some(a), "Lease besteht noch");
        assert!(pool.release(mac(1), a));
        assert_eq!(pool.by_ip.len(), 0);
    }

    #[test]
    fn full_pool_answers_without_scanning() {
        let now = Instant::now();
        let mut pool = LeasePool::new(Ipv4Addr::new(10, 0, 0, 10), 3, Ipv4Addr::new(10, 0, 0, 11));
        assert!(pool.offer(mac(1), None, now).is_some());
        assert!(pool.offer(mac(2), None, now).is_some());
        assert!(pool.is_full(), "3 Adressen, eine davon ist die Server-IP");
        assert_eq!(pool.offer(mac(3), None, now), None);
        // Abgelaufene Angebote machen wieder Platz; der Index bleibt stimmig.
        let later = now + OFFER_HOLD + Duration::from_secs(1);
        assert!(pool.offer(mac(3), None, later).is_some());
        assert_eq!(pool.by_ip.len(), pool.by_mac.len());
    }

    #[test]
    fn giaddr_must_be_unicast() {
        assert!(acceptable_giaddr(Ipv4Addr::UNSPECIFIED));
        assert!(acceptable_giaddr(Ipv4Addr::new(10, 20, 0, 1)));
        for bad in [
            Ipv4Addr::BROADCAST,
            Ipv4Addr::new(224, 0, 0, 1),
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(0, 1, 2, 3),
        ] {
            assert!(!acceptable_giaddr(bad), "{bad}");
        }
    }

    #[test]
    fn reply_destinations() {
        let src: SocketAddr = "0.0.0.0:68".parse().unwrap();
        let mut p = discover([1; 6], &[]);
        assert_eq!(
            destination(&p, MessageType::Offer, src, false),
            "255.255.255.255:68".parse().unwrap()
        );
        p.ciaddr = Ipv4Addr::new(10, 0, 0, 5);
        assert_eq!(
            destination(&p, MessageType::Ack, src, false),
            "10.0.0.5:68".parse().unwrap()
        );
        assert_eq!(
            destination(&p, MessageType::Nak, src, false),
            "255.255.255.255:68".parse().unwrap()
        );
        p.giaddr = Ipv4Addr::new(10, 9, 9, 1);
        assert_eq!(
            destination(&p, MessageType::Ack, src, false),
            "10.9.9.1:67".parse().unwrap()
        );
        let pxe_src: SocketAddr = "10.0.0.5:4011".parse().unwrap();
        assert_eq!(destination(&p, MessageType::Ack, pxe_src, true), pxe_src);
    }

    fn server(mode: DhcpMode) -> DhcpServer {
        let cfg = DhcpConfig {
            enabled: true,
            mode,
            pool_start: Ipv4Addr::new(127, 0, 0, 100),
            pool_size: 10,
            subnet_mask: Ipv4Addr::new(255, 0, 0, 0),
            gateway: Some(Ipv4Addr::new(127, 0, 0, 254)),
            dns: vec![Ipv4Addr::new(1, 1, 1, 1)],
            ..DhcpConfig::default()
        };
        let ctx = DhcpContext {
            cfg,
            server_ip: Ipv4Addr::new(127, 0, 0, 1),
            bind_ip: Ipv4Addr::LOCALHOST,
            device: None,
            http_base: None,
            state: SharedState::new(),
        };
        // Sockets auf freien Loopback-Ports – getestet wird nur die Antwortlogik.
        let main = broadcast_socket(Ipv4Addr::LOCALHOST, 0, None).unwrap();
        let pxe = (mode == DhcpMode::Proxy)
            .then(|| broadcast_socket(Ipv4Addr::LOCALHOST, 0, None).unwrap());
        DhcpServer {
            main,
            pxe,
            pool: Mutex::new(LeasePool::new(
                ctx.cfg.pool_start,
                ctx.cfg.pool_size,
                ctx.server_ip,
            )),
            ctx: Arc::new(ctx),
        }
    }

    #[tokio::test]
    async fn full_mode_discover_request_flow() {
        let s = server(DhcpMode::Full);
        let pxe = discover(
            [9; 6],
            &[
                (opt::VENDOR_CLASS, b"PXEClient:Arch:00007"),
                (opt::CLIENT_ARCH, &[0, 7]),
            ],
        );
        let boot = choose_boot(&pxe, &s.ctx.cfg.boot, None);
        let offer = s
            .handle_full(&pxe, MessageType::Discover, pxe.mac(), Some(&boot))
            .unwrap();
        assert_eq!(offer.message_type(), Some(MessageType::Offer));
        assert_eq!(offer.yiaddr, Ipv4Addr::new(127, 0, 0, 100));
        assert_eq!(offer.file, "ipxe.efi");
        assert_eq!(offer.siaddr, Ipv4Addr::new(127, 0, 0, 1));
        assert_eq!(offer.get(opt::ROUTER), Some(&[127, 0, 0, 254][..]));

        let mut req = pxe.clone();
        req.set(opt::MESSAGE_TYPE, [MessageType::Request as u8]);
        req.set(opt::REQUESTED_IP, offer.yiaddr.octets());
        req.set(opt::SERVER_ID, [127, 0, 0, 1]);
        let ack = s
            .handle_full(&req, MessageType::Request, req.mac(), Some(&boot))
            .unwrap();
        assert_eq!(ack.message_type(), Some(MessageType::Ack));
        assert_eq!(
            s.ctx.state.clients.mac_for_ip(offer.yiaddr),
            Some(req.mac())
        );

        // Ein anderer Client kann dieselbe IP nicht anfordern → NAK.
        let mut other = req.clone();
        other.chaddr[5] = 1;
        let nak = s
            .handle_full(&other, MessageType::Request, other.mac(), None)
            .unwrap();
        assert_eq!(nak.message_type(), Some(MessageType::Nak));

        // REQUEST an fremden Server → still verwerfen.
        let mut foreign = req.clone();
        foreign.set(opt::SERVER_ID, [10, 1, 1, 1]);
        assert!(
            s.handle_full(&foreign, MessageType::Request, foreign.mac(), None)
                .is_none()
        );
    }

    #[tokio::test]
    async fn proxy_mode_only_answers_pxe_clients() {
        let s = server(DhcpMode::Proxy);
        let plain = discover([1; 6], &[]);
        assert!(
            s.handle_proxy(&plain, MessageType::Discover, false, None)
                .is_none()
        );

        let pxe = discover(
            [2; 6],
            &[
                (opt::VENDOR_CLASS, b"PXEClient:Arch:00000"),
                (opt::CLIENT_ARCH, &[0, 0]),
                (opt::CLIENT_GUID, &[0, 1, 2]),
            ],
        );
        let boot = choose_boot(&pxe, &s.ctx.cfg.boot, None);
        let offer = s
            .handle_proxy(&pxe, MessageType::Discover, false, Some(&boot))
            .unwrap();
        assert_eq!(offer.message_type(), Some(MessageType::Offer));
        assert!(
            offer.yiaddr.is_unspecified(),
            "ProxyDHCP vergibt keine Adresse"
        );
        assert_eq!(offer.file, "undionly.kpxe");
        assert_eq!(offer.get(opt::VENDOR_CLASS), Some(&b"PXEClient"[..]));
        assert_eq!(offer.get(opt::VENDOR_SPECIFIC), Some(&[6, 1, 8, 255][..]));
        assert_eq!(offer.get(opt::CLIENT_GUID), Some(&[0, 1, 2][..]));

        let mut req = pxe.clone();
        req.set(opt::MESSAGE_TYPE, [MessageType::Request as u8]);
        let ack = s
            .handle_proxy(&req, MessageType::Request, true, Some(&boot))
            .unwrap();
        assert_eq!(ack.message_type(), Some(MessageType::Ack));
        // REQUEST an den Haupt-DHCP (Port 67, fremde Server-ID) ignorieren.
        req.set(opt::SERVER_ID, [10, 0, 0, 1]);
        assert!(
            s.handle_proxy(&req, MessageType::Request, false, Some(&boot))
                .is_none()
        );
    }

    /// Client in einem anderen VLAN: Der Router relayt das DISCOVER (giaddr gesetzt),
    /// das PXE-REQUEST kommt danach geroutet per Unicast auf Port 4011.
    #[tokio::test]
    async fn proxy_mode_answers_relayed_clients() {
        let s = server(DhcpMode::Proxy);
        let relay = Ipv4Addr::new(10, 20, 0, 1);
        let mut pxe = discover(
            [3; 6],
            &[
                (opt::VENDOR_CLASS, b"PXEClient:Arch:00007"),
                (opt::CLIENT_ARCH, &[0, 7]),
            ],
        );
        pxe.giaddr = relay;
        let boot = choose_boot(&pxe, &s.ctx.cfg.boot, None);

        let relay_src: SocketAddr = "10.20.0.1:67".parse().unwrap();
        let offer = s
            .handle_proxy(&pxe, MessageType::Discover, false, Some(&boot))
            .unwrap();
        assert_eq!(offer.message_type(), Some(MessageType::Offer));
        assert_eq!(offer.giaddr, relay, "giaddr bleibt für den Relay erhalten");
        assert_eq!(
            destination(&pxe, MessageType::Offer, relay_src, false),
            "10.20.0.1:67".parse().unwrap(),
            "OFFER geht an den Relay, nicht als Broadcast"
        );
        assert!(offer.yiaddr.is_unspecified());
        assert_eq!(offer.get(opt::SERVER_ID), Some(&[127, 0, 0, 1][..]));
        assert_eq!(offer.siaddr, Ipv4Addr::new(127, 0, 0, 1));
        assert_eq!(offer.file, "ipxe.efi");
        assert_eq!(offer.get(opt::BOOTFILE), Some(&b"ipxe.efi"[..]));
        assert_eq!(offer.get(opt::VENDOR_CLASS), Some(&b"PXEClient"[..]));
        assert_eq!(offer.get(opt::VENDOR_SPECIFIC), Some(&[6, 1, 8, 255][..]));

        // Der Client hat jetzt eine Adresse vom echten DHCP und fragt direkt an.
        let mut req = pxe.clone();
        req.giaddr = Ipv4Addr::UNSPECIFIED;
        req.ciaddr = Ipv4Addr::new(10, 20, 0, 57);
        req.set(opt::MESSAGE_TYPE, [MessageType::Request as u8]);
        let client_src: SocketAddr = "10.20.0.57:4011".parse().unwrap();
        let ack = s
            .handle_proxy(&req, MessageType::Request, true, Some(&boot))
            .unwrap();
        assert_eq!(ack.message_type(), Some(MessageType::Ack));
        assert_eq!(ack.file, "ipxe.efi");
        assert_eq!(
            destination(&req, MessageType::Ack, client_src, true),
            client_src,
            "ACK geht per Unicast zurück an den Client"
        );

        // ROMs, die das REQUEST an Port 67 broadcasten: wieder über den Relay.
        let mut bcast = pxe.clone();
        bcast.set(opt::MESSAGE_TYPE, [MessageType::Request as u8]);
        bcast.set(opt::SERVER_ID, [127, 0, 0, 1]);
        let ack = s
            .handle_proxy(&bcast, MessageType::Request, false, Some(&boot))
            .unwrap();
        assert_eq!(ack.giaddr, relay);
        assert_eq!(
            destination(&bcast, MessageType::Ack, relay_src, false),
            "10.20.0.1:67".parse().unwrap()
        );
    }
}
