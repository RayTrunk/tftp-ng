//! Laufzeitzustand, den die Dienste schreiben und die GUI liest:
//! laufende/abgeschlossene Transfers, DHCP/PXE-Clients, Dienst-Status, Syslog-Puffer.

use std::collections::{BTreeMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use crate::net::MacAddr;
use crate::servers::ServiceKind;
use crate::servers::syslog::SyslogStore;

/// Sperrt einen Mutex und ignoriert Poisoning (ein Panic soll die UI nicht blockieren).
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Default)]
pub struct SharedState {
    pub transfers: TransferTable,
    pub clients: ClientTable,
    pub syslog: SyslogStore,
    services: Mutex<BTreeMap<ServiceKind, ServiceStatus>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceStatus {
    Stopped,
    /// Läuft; enthält die gebundene Adresse.
    Running(String),
    Failed(String),
}

impl SharedState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn set_status(&self, service: ServiceKind, status: ServiceStatus) {
        lock(&self.services).insert(service, status);
    }

    pub fn status(&self, service: ServiceKind) -> ServiceStatus {
        lock(&self.services)
            .get(&service)
            .cloned()
            .unwrap_or(ServiceStatus::Stopped)
    }

    /// Markiert alle laufenden Dienste als gestoppt (Fehlerzustände bleiben sichtbar).
    pub fn mark_all_stopped(&self) {
        for status in lock(&self.services).values_mut() {
            if matches!(status, ServiceStatus::Running(_)) {
                *status = ServiceStatus::Stopped;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Transfers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Server → Client (RRQ / HTTP GET).
    Download,
    /// Client → Server (WRQ / HTTP PUT).
    Upload,
}

#[derive(Debug)]
pub struct Transfer {
    pub id: u64,
    pub service: ServiceKind,
    pub direction: Direction,
    pub peer: SocketAddr,
    pub file: String,
    pub total: Option<u64>,
    bytes: AtomicU64,
    started: Instant,
    pub started_at: SystemTime,
    outcome: Mutex<Option<(Duration, Result<(), String>)>>,
}

impl Transfer {
    pub fn add_bytes(&self, n: u64) {
        self.bytes.fetch_add(n, Ordering::Relaxed);
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    pub fn finish(&self, result: Result<(), String>) {
        let mut outcome = lock(&self.outcome);
        if outcome.is_none() {
            *outcome = Some((self.started.elapsed(), result));
        }
    }

    pub fn is_finished(&self) -> bool {
        lock(&self.outcome).is_some()
    }

    pub fn snapshot(&self) -> TransferSnapshot {
        let outcome = lock(&self.outcome).clone();
        let elapsed = outcome
            .as_ref()
            .map(|(d, _)| *d)
            .unwrap_or_else(|| self.started.elapsed());
        let bytes = self.bytes();
        let secs = elapsed.as_secs_f64();
        TransferSnapshot {
            id: self.id,
            service: self.service,
            direction: self.direction,
            peer: self.peer,
            file: self.file.clone(),
            total: self.total,
            bytes,
            elapsed,
            rate_bps: if secs > 0.0 { bytes as f64 / secs } else { 0.0 },
            started_at: self.started_at,
            result: outcome.map(|(_, r)| r),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TransferSnapshot {
    pub id: u64,
    pub service: ServiceKind,
    pub direction: Direction,
    pub peer: SocketAddr,
    pub file: String,
    pub total: Option<u64>,
    pub bytes: u64,
    pub elapsed: Duration,
    /// Durchschnittliche Datenrate in Byte/s.
    pub rate_bps: f64,
    pub started_at: SystemTime,
    /// `None` = läuft noch.
    pub result: Option<Result<(), String>>,
}

impl TransferSnapshot {
    pub fn progress(&self) -> Option<f32> {
        self.total
            .filter(|t| *t > 0)
            .map(|t| (self.bytes as f64 / t as f64).min(1.0) as f32)
    }
}

/// Maximal vorgehaltene Transfers (abgeschlossene werden zuerst verdrängt).
const MAX_TRANSFERS: usize = 500;

#[derive(Debug, Default)]
pub struct TransferTable {
    inner: Mutex<VecDeque<Arc<Transfer>>>,
    next_id: AtomicU64,
}

impl TransferTable {
    pub fn begin(
        &self,
        service: ServiceKind,
        direction: Direction,
        peer: SocketAddr,
        file: impl Into<String>,
        total: Option<u64>,
    ) -> Arc<Transfer> {
        let transfer = Arc::new(Transfer {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            service,
            direction,
            peer,
            file: file.into(),
            total,
            bytes: AtomicU64::new(0),
            started: Instant::now(),
            started_at: SystemTime::now(),
            outcome: Mutex::new(None),
        });
        let mut list = lock(&self.inner);
        if list.len() >= MAX_TRANSFERS {
            if let Some(pos) = list.iter().position(|t| t.is_finished()) {
                list.remove(pos);
            } else {
                list.pop_front();
            }
        }
        list.push_back(transfer.clone());
        transfer
    }

    /// Neueste zuerst.
    pub fn snapshot(&self) -> Vec<TransferSnapshot> {
        lock(&self.inner)
            .iter()
            .rev()
            .map(|t| t.snapshot())
            .collect()
    }

    pub fn active_count(&self) -> usize {
        lock(&self.inner)
            .iter()
            .filter(|t| !t.is_finished())
            .count()
    }

    pub fn clear_finished(&self) {
        lock(&self.inner).retain(|t| !t.is_finished());
    }
}

// ---------------------------------------------------------------------------
// DHCP / PXE-Clients
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ClientRecord {
    pub mac: MacAddr,
    pub ip: Option<Ipv4Addr>,
    pub hostname: Option<String>,
    /// Erkannte Architektur (Option 93) als Anzeigetext.
    pub arch: Option<String>,
    pub vendor_class: Option<String>,
    pub ipxe: bool,
    pub bootfile: Option<String>,
    pub lease_expires: Option<SystemTime>,
    pub last_seen: SystemTime,
    /// Letzter DHCP-Nachrichtentyp, z. B. `DISCOVER`.
    pub last_message: String,
    /// Nur per ProxyDHCP bedient (keine eigene Adressvergabe).
    pub proxy: bool,
}

impl ClientRecord {
    fn new(mac: MacAddr) -> Self {
        Self {
            mac,
            ip: None,
            hostname: None,
            arch: None,
            vendor_class: None,
            ipxe: false,
            bootfile: None,
            lease_expires: None,
            last_seen: SystemTime::now(),
            last_message: String::new(),
            proxy: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct ClientTable {
    inner: Mutex<BTreeMap<MacAddr, ClientRecord>>,
}

/// Höchstzahl gemerkter DHCP-Clients. Jede Anfrage mit neuer MAC legt einen Eintrag an;
/// ohne Grenze könnte ein Host mit zufälligen MACs den Speicher füllen.
pub const MAX_CLIENTS: usize = 1024;
/// Längste gespeicherte Texte aus Client-Anfragen (Hostname, Vendor-Class, Bootdatei).
const MAX_CLIENT_TEXT: usize = 128;

fn clip(s: &mut Option<String>) {
    if let Some(v) = s
        && v.len() > MAX_CLIENT_TEXT
    {
        let mut end = MAX_CLIENT_TEXT;
        while !v.is_char_boundary(end) {
            end -= 1;
        }
        v.truncate(end);
    }
}

impl ClientTable {
    pub fn upsert(&self, mac: MacAddr, update: impl FnOnce(&mut ClientRecord)) {
        let mut map = lock(&self.inner);
        if !map.contains_key(&mac) && map.len() >= MAX_CLIENTS {
            // Platz schaffen: zuerst den ältesten Eintrag ohne gültige Lease.
            let now = SystemTime::now();
            let leased = |r: &ClientRecord| r.lease_expires.is_some_and(|t| t > now);
            let victim = map
                .values()
                .filter(|r| !leased(r))
                .min_by_key(|r| r.last_seen)
                .or_else(|| map.values().min_by_key(|r| r.last_seen))
                .map(|r| r.mac);
            if let Some(v) = victim {
                map.remove(&v);
            }
        }
        let rec = map.entry(mac).or_insert_with(|| ClientRecord::new(mac));
        rec.last_seen = SystemTime::now();
        update(rec);
        clip(&mut rec.hostname);
        clip(&mut rec.vendor_class);
        clip(&mut rec.bootfile);
    }

    /// MAC eines Clients anhand seiner IP (für Template-Platzhalter).
    pub fn mac_for_ip(&self, ip: Ipv4Addr) -> Option<MacAddr> {
        lock(&self.inner)
            .values()
            .find(|r| r.ip == Some(ip))
            .map(|r| r.mac)
    }

    pub fn snapshot(&self) -> Vec<ClientRecord> {
        let mut list: Vec<_> = lock(&self.inner).values().cloned().collect();
        list.sort_by_key(|r| std::cmp::Reverse(r.last_seen));
        list
    }

    pub fn clear(&self) {
        lock(&self.inner).clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_lifecycle() {
        let table = TransferTable::default();
        let t = table.begin(
            ServiceKind::Tftp,
            Direction::Download,
            "10.0.0.2:1234".parse().unwrap(),
            "boot.img",
            Some(1000),
        );
        t.add_bytes(250);
        assert_eq!(table.active_count(), 1);
        let s = &table.snapshot()[0];
        assert_eq!(s.progress(), Some(0.25));
        assert!(s.result.is_none());

        t.finish(Ok(()));
        t.finish(Err("ignoriert".into()));
        assert_eq!(table.active_count(), 0);
        assert_eq!(table.snapshot()[0].result, Some(Ok(())));
        table.clear_finished();
        assert!(table.snapshot().is_empty());
    }

    #[test]
    fn transfer_table_is_bounded() {
        let table = TransferTable::default();
        for i in 0..(MAX_TRANSFERS + 10) {
            let t = table.begin(
                ServiceKind::Http,
                Direction::Download,
                "10.0.0.2:80".parse().unwrap(),
                format!("f{i}"),
                None,
            );
            t.finish(Ok(()));
        }
        assert_eq!(table.snapshot().len(), MAX_TRANSFERS);
    }

    #[test]
    fn client_lookup_by_ip() {
        let clients = ClientTable::default();
        let mac = MacAddr([0, 1, 2, 3, 4, 5]);
        clients.upsert(mac, |r| r.ip = Some(Ipv4Addr::new(10, 0, 0, 7)));
        assert_eq!(clients.mac_for_ip(Ipv4Addr::new(10, 0, 0, 7)), Some(mac));
        assert_eq!(clients.mac_for_ip(Ipv4Addr::new(10, 0, 0, 8)), None);
    }

    #[test]
    fn client_table_is_bounded_and_keeps_leases() {
        let clients = ClientTable::default();
        let mac = |i: usize| MacAddr([2, 0, 0, (i >> 16) as u8, (i >> 8) as u8, i as u8]);
        // Der erste Client hat eine gültige Lease und muss die Flut überstehen.
        clients.upsert(mac(0), |r| {
            r.lease_expires = Some(SystemTime::now() + std::time::Duration::from_secs(3600));
            r.hostname = Some("x".repeat(5000));
        });
        for i in 1..(MAX_CLIENTS * 3) {
            clients.upsert(mac(i), |r| r.vendor_class = Some("PXEClient".into()));
        }
        let list = clients.snapshot();
        assert_eq!(list.len(), MAX_CLIENTS);
        let first = list
            .iter()
            .find(|r| r.mac == mac(0))
            .expect("Lease-Inhaber bleibt");
        assert_eq!(
            first.hostname.as_deref().map(str::len),
            Some(MAX_CLIENT_TEXT)
        );
        assert!(list.iter().any(|r| r.mac == mac(MAX_CLIENTS * 3 - 1)));
    }
}
