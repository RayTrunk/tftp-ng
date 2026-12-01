//! Syslog-Empfänger (UDP) mit Parser für RFC 3164 (BSD) und RFC 5424.

use std::collections::VecDeque;
use std::fmt;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::security::ClientFilter;
use crate::state::{SharedState, lock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Emergency = 0,
    Alert = 1,
    Critical = 2,
    Error = 3,
    Warning = 4,
    Notice = 5,
    Info = 6,
    Debug = 7,
}

impl Severity {
    pub const ALL: [Severity; 8] = [
        Severity::Emergency,
        Severity::Alert,
        Severity::Critical,
        Severity::Error,
        Severity::Warning,
        Severity::Notice,
        Severity::Info,
        Severity::Debug,
    ];

    pub fn from_code(c: u8) -> Self {
        Self::ALL[usize::from(c.min(7))]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Emergency => "emerg",
            Self::Alert => "alert",
            Self::Critical => "crit",
            Self::Error => "err",
            Self::Warning => "warning",
            Self::Notice => "notice",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }

    /// Grobe Klasse für die UI-Filter (Error / Warning / Info).
    pub fn class(self) -> SeverityClass {
        match self {
            Self::Emergency | Self::Alert | Self::Critical | Self::Error => SeverityClass::Error,
            Self::Warning => SeverityClass::Warning,
            _ => SeverityClass::Info,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeverityClass {
    Error,
    Warning,
    Info,
}

const FACILITIES: [&str; 24] = [
    "kern", "user", "mail", "daemon", "auth", "syslog", "lpr", "news", "uucp", "cron", "authpriv",
    "ftp", "ntp", "audit", "alert", "clock", "local0", "local1", "local2", "local3", "local4",
    "local5", "local6", "local7",
];

pub fn facility_name(code: u8) -> &'static str {
    FACILITIES
        .get(usize::from(code))
        .copied()
        .unwrap_or("unknown")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Rfc3164,
    Rfc5424,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub facility: u8,
    pub severity: Severity,
    pub format: Format,
    /// Zeitstempel so, wie ihn der Absender geschickt hat.
    pub timestamp: Option<String>,
    pub hostname: Option<String>,
    pub app: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyslogMessage {
    pub seq: u64,
    pub received: SystemTime,
    pub source: IpAddr,
    pub parsed: Parsed,
}

impl fmt::Display for SyslogMessage {
    /// Exportformat: `<Empfangszeit> <Quelle> <facility>.<severity> <host> <app>: <msg>`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let t: chrono::DateTime<chrono::Local> = self.received.into();
        let p = &self.parsed;
        write!(
            f,
            "{} {} {}.{} {} {}: {}",
            t.format("%Y-%m-%dT%H:%M:%S"),
            self.source,
            facility_name(p.facility),
            p.severity.label(),
            p.hostname.as_deref().unwrap_or("-"),
            p.app.as_deref().unwrap_or("-"),
            p.message
        )
    }
}

fn nil(s: &str) -> Option<String> {
    (s != "-" && !s.is_empty()).then(|| s.to_string())
}

/// Längste gespeicherte Meldung; der Rest wird abgeschnitten. RFC 5424 empfiehlt Empfängern
/// mindestens 2048 Bytes.
pub const MAX_MESSAGE_BYTES: usize = 4096;

/// Gewünschter UDP-Empfangspuffer (SO_RCVBUF). Linux kappt auf `net.core.rmem_max`.
const RECV_BUFFER: usize = 4 * 1024 * 1024;

/// Steuer- und Bidi-Zeichen sichtbar machen (`\n`, `\u{202e}`): Sonst könnte ein Absender
/// Zeilen in Log und Syslog-Datei fälschen oder die Anzeige umdrehen.
fn neutralize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let bidi = matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
        if (c.is_control() && c != '\t') || bidi {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// Parst eine Syslog-Nachricht. Fehlt der PRI-Teil, gilt `user.notice` (RFC 3164 §4.3.3).
pub fn parse(raw: &[u8]) -> Parsed {
    let raw = &raw[..raw.len().min(MAX_MESSAGE_BYTES)];
    let text = String::from_utf8_lossy(raw);
    let text = neutralize(text.trim_end_matches(['\n', '\r', '\0']));
    let text = text.as_str();

    let (pri, rest) = match text.strip_prefix('<').and_then(|r| r.split_once('>')) {
        Some((num, rest))
            if (1..=3).contains(&num.len()) && num.bytes().all(|b| b.is_ascii_digit()) =>
        {
            match num.parse::<u8>() {
                Ok(p) if p <= 191 => (p, rest),
                _ => (13, text),
            }
        }
        _ => (13, text),
    };
    let facility = pri >> 3;
    let severity = Severity::from_code(pri & 7);

    if let Some(r) = rest.strip_prefix("1 ") {
        return parse_5424(facility, severity, r);
    }
    parse_3164(facility, severity, rest)
}

fn parse_5424(facility: u8, severity: Severity, rest: &str) -> Parsed {
    let mut it = rest.splitn(6, ' ');
    let timestamp = it.next().and_then(nil);
    let hostname = it.next().and_then(nil);
    let app = it.next().and_then(nil);
    let _procid = it.next();
    let _msgid = it.next();
    let remainder = it.next().unwrap_or("");
    let message = skip_structured_data(remainder)
        .trim_start_matches('\u{feff}')
        .to_string();
    Parsed {
        facility,
        severity,
        format: Format::Rfc5424,
        timestamp,
        hostname,
        app,
        message,
    }
}

/// Überspringt `-` oder `[id k="v"]…`-Blöcke (inkl. escapter `]` in Werten).
fn skip_structured_data(s: &str) -> &str {
    if let Some(r) = s.strip_prefix('-') {
        return r.strip_prefix(' ').unwrap_or(r);
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] == b'[' {
        let mut in_quotes = false;
        i += 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' if in_quotes => i += 1,
                b'"' => in_quotes = !in_quotes,
                b']' if !in_quotes => {
                    i += 1;
                    break;
                }
                _ => {}
            }
            i += 1;
        }
    }
    let r = &s[i.min(s.len())..];
    r.strip_prefix(' ').unwrap_or(r)
}

fn parse_3164(facility: u8, severity: Severity, rest: &str) -> Parsed {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let b = rest.as_bytes();
    let has_ts = rest.len() >= 16
        && MONTHS.contains(&rest.get(0..3).unwrap_or(""))
        && b[3] == b' '
        && b[6] == b' '
        && b[9] == b':'
        && b[12] == b':'
        && b[15] == b' ';

    let (timestamp, body) = if has_ts {
        (Some(rest[..15].to_string()), &rest[16..])
    } else {
        (None, rest)
    };

    // Mit Zeitstempel folgt der Hostname; danach optional "TAG[pid]: ".
    let (hostname, body) = match (has_ts, body.split_once(' ')) {
        (true, Some((host, r))) => (Some(host.to_string()), r),
        _ => (None, body),
    };
    let (app, message) = split_tag(body);
    Parsed {
        facility,
        severity,
        format: if has_ts {
            Format::Rfc3164
        } else {
            Format::Unknown
        },
        timestamp,
        hostname,
        app,
        message,
    }
}

fn split_tag(body: &str) -> (Option<String>, String) {
    let limit = body.len().min(48);
    let head = &body[..body.floor_char_boundary(limit)];
    if let Some(pos) = head.find(':') {
        let tag = &body[..pos];
        if !tag.is_empty() && !tag.contains(' ') {
            let app = tag.split('[').next().unwrap_or(tag);
            return (
                Some(app.to_string()),
                body[pos + 1..].trim_start().to_string(),
            );
        }
    }
    (None, body.to_string())
}

// ---------------------------------------------------------------------------
// Speicher
// ---------------------------------------------------------------------------

const MAX_MESSAGES: usize = 20_000;

#[derive(Debug, Default)]
struct Ring {
    list: VecDeque<SyslogMessage>,
    next_seq: u64,
}

/// Begrenzter Puffer für empfangene Meldungen (für Tabelle und Export).
#[derive(Debug, Default)]
pub struct SyslogStore {
    inner: Mutex<Ring>,
}

impl SyslogStore {
    pub fn push(&self, source: IpAddr, parsed: Parsed) -> SyslogMessage {
        let mut r = lock(&self.inner);
        let msg = SyslogMessage {
            seq: r.next_seq,
            received: SystemTime::now(),
            source,
            parsed,
        };
        r.next_seq += 1;
        if r.list.len() >= MAX_MESSAGES {
            r.list.pop_front();
        }
        r.list.push_back(msg.clone());
        msg
    }

    pub fn since(&self, from: u64) -> Vec<SyslogMessage> {
        let r = lock(&self.inner);
        let skip = r.list.partition_point(|m| m.seq < from);
        r.list.iter().skip(skip).cloned().collect()
    }

    pub fn len(&self) -> usize {
        lock(&self.inner).list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&self) {
        lock(&self.inner).list.clear();
    }
}

/// Schreibt Meldungen im Exportformat in eine Datei.
pub fn export(messages: &[SyslogMessage], path: &Path) -> io::Result<()> {
    let mut f = io::BufWriter::new(std::fs::File::create(path)?);
    for m in messages {
        writeln!(f, "{m}")?;
    }
    f.flush()
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// Mitschnitt-Datei mit Rotation.
#[derive(Debug, Clone)]
pub struct SaveFile {
    pub path: PathBuf,
    /// Ab dieser Größe wird rotiert; `None` = nie.
    pub rotate_at: Option<u64>,
    /// Anzahl aufbewahrter alter Dateien (`.1` … `.N`).
    pub keep: u32,
}

pub struct SyslogServer {
    socket: UdpSocket,
    state: Arc<SharedState>,
    filter: ClientFilter,
    save_file: Option<SaveFile>,
}

impl SyslogServer {
    pub async fn bind(
        addr: SocketAddr,
        state: Arc<SharedState>,
        filter: ClientFilter,
        save_file: Option<SaveFile>,
    ) -> io::Result<Self> {
        let socket = UdpSocket::bind(addr).await?;
        // Großer Empfangspuffer: Geräte schicken nach einem Fehler oft hunderte Zeilen auf
        // einmal. Mit dem kleinen Standardpuffer (Windows: 64 KiB) verwirft das System sonst
        // Meldungen, bevor wir sie lesen. Scheitert das, läuft der Server mit dem Standard.
        let sock = socket2::SockRef::from(&socket);
        if let Err(e) = sock.set_recv_buffer_size(RECV_BUFFER) {
            warn!(target: "syslog", "{}", crate::trf!(
                "Empfangspuffer nicht vergrößerbar: {e}",
                "Cannot enlarge receive buffer: {e}"
            ));
        }
        debug!(target: "syslog", "SO_RCVBUF = {:?}", sock.recv_buffer_size());
        Ok(Self {
            socket,
            state,
            filter,
            save_file,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub async fn run(self, token: CancellationToken) {
        let mut file = self
            .save_file
            .as_ref()
            .and_then(|s| open_save_file(&s.path));
        let mut buf = vec![0u8; 65536];
        loop {
            let (n, peer) = tokio::select! {
                _ = token.cancelled() => break,
                r = self.socket.recv_from(&mut buf) => match r {
                    Ok(v) => v,
                    Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                    Err(e) => {
                        warn!(target: "syslog", "{}", crate::trf!("Empfangsfehler: {e}", "Receive error: {e}"));
                        continue;
                    }
                },
            };
            if !self.filter.is_allowed(peer.ip()) {
                continue;
            }
            let msg = self.state.syslog.push(peer.ip(), parse(&buf[..n]));
            let p = &msg.parsed;
            info!(
                target: "syslog",
                "{} [{}.{}] {} {}: {}",
                peer.ip(),
                facility_name(p.facility),
                p.severity.label(),
                p.hostname.as_deref().unwrap_or("-"),
                p.app.as_deref().unwrap_or("-"),
                p.message
            );
            if let Some((f, size)) = file.as_mut() {
                let line = format!("{msg}\n");
                if let Err(e) = f.write_all(line.as_bytes()) {
                    warn!(target: "syslog", "{}", crate::trf!(
                        "Schreiben in Syslog-Datei fehlgeschlagen: {e}",
                        "Writing to syslog file failed: {e}"
                    ));
                    file = None;
                } else {
                    *size += line.len() as u64;
                    if let Some(s) = self.save_file.as_ref()
                        && s.rotate_at.is_some_and(|limit| *size >= limit)
                    {
                        drop(file.take());
                        file = rotate_save_file(&s.path, s.keep);
                    }
                }
            }
        }
        info!(target: "syslog", "{}", crate::tr!("Syslog-Server gestoppt", "Syslog server stopped"));
    }
}

/// Öffnet die Syslog-Datei zum Anhängen; liefert sie mit ihrer aktuellen Größe.
fn open_save_file(p: &Path) -> Option<(std::fs::File, u64)> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .and_then(|f| Ok((f.metadata()?.len(), f)))
        .map(|(len, f)| (f, len))
        .map_err(|e| {
            warn!(target: "syslog", "{}", crate::trf!(
                "Syslog-Datei {} nicht öffnbar: {e}",
                "Cannot open syslog file {}: {e}",
                p.display()
            ))
        })
        .ok()
}

/// `<datei>.<n>`
fn generation(p: &Path, n: u32) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(format!(".{n}"));
    PathBuf::from(s)
}

/// Rotiert wie logrotate: `.N-1` → `.N`, …, `.1` → `.2`, volle Datei → `.1`; die bisher
/// älteste (`.N`) fällt weg. Der Platzbedarf bleibt so bei höchstens `keep + 1` Dateien.
/// Mit `keep == 0` wird die volle Datei verworfen und neu begonnen.
fn rotate_save_file(p: &Path, keep: u32) -> Option<(std::fs::File, u64)> {
    if keep == 0 {
        if let Err(e) = std::fs::remove_file(p) {
            warn!(target: "syslog", "{}", crate::trf!(
                "Syslog-Datei {} nicht rotierbar: {e}",
                "Cannot rotate syslog file {}: {e}",
                p.display()
            ));
            return None;
        }
        info!(target: "syslog", "{}", crate::tr!(
            "Syslog-Datei voll, neu begonnen (keine alten Dateien aufbewahrt)",
            "Syslog file full, started over (no old files kept)"
        ));
        return open_save_file(p);
    }
    let _ = std::fs::remove_file(generation(p, keep));
    for n in (1..keep).rev() {
        let from = generation(p, n);
        if from.exists() {
            let _ = std::fs::rename(&from, generation(p, n + 1));
        }
    }
    let old = generation(p, 1);
    if let Err(e) = std::fs::rename(p, &old) {
        warn!(target: "syslog", "{}", crate::trf!(
            "Syslog-Datei {} nicht rotierbar: {e}",
            "Cannot rotate syslog file {}: {e}",
            p.display()
        ));
        return None;
    }
    info!(target: "syslog", "{}", crate::trf!(
        "Syslog-Datei voll, fortgesetzt in neuer Datei (vorherige: {})",
        "Syslog file full, continuing in a new file (previous: {})",
        old.display()
    ));
    open_save_file(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3164() {
        let p = parse(
            b"<34>Oct 11 22:14:15 mymachine su[123]: 'su root' failed for lonvick on /dev/pts/8\n",
        );
        assert_eq!(p.facility, 4);
        assert_eq!(p.severity, Severity::Critical);
        assert_eq!(p.format, Format::Rfc3164);
        assert_eq!(p.timestamp.as_deref(), Some("Oct 11 22:14:15"));
        assert_eq!(p.hostname.as_deref(), Some("mymachine"));
        assert_eq!(p.app.as_deref(), Some("su"));
        assert_eq!(p.message, "'su root' failed for lonvick on /dev/pts/8");
    }

    #[test]
    fn rfc3164_space_padded_day() {
        let p = parse(
            b"<190>Feb  5 01:02:03 switch01 %LINK-3-UPDOWN: Interface Gi0/1, changed state to down",
        );
        assert_eq!(p.facility, 23);
        assert_eq!(p.severity, Severity::Info);
        assert_eq!(p.hostname.as_deref(), Some("switch01"));
        assert_eq!(p.app.as_deref(), Some("%LINK-3-UPDOWN"));
    }

    #[test]
    fn rfc5424_with_structured_data() {
        let p = parse(
            b"<165>1 2003-10-11T22:14:15.003Z mymachine.example.com evntslog - ID47 [exampleSDID@32473 iut=\"3\" eventSource=\"App]lication\"] An application event",
        );
        assert_eq!(p.format, Format::Rfc5424);
        assert_eq!(p.facility, 20);
        assert_eq!(p.severity, Severity::Notice);
        assert_eq!(p.timestamp.as_deref(), Some("2003-10-11T22:14:15.003Z"));
        assert_eq!(p.hostname.as_deref(), Some("mymachine.example.com"));
        assert_eq!(p.app.as_deref(), Some("evntslog"));
        assert_eq!(p.message, "An application event");
    }

    #[test]
    fn rfc5424_nil_fields() {
        let p = parse("<14>1 - - - - - - \u{feff}Hallo Welt".as_bytes());
        assert_eq!(p.hostname, None);
        assert_eq!(p.message, "Hallo Welt");
    }

    #[test]
    fn missing_or_invalid_pri() {
        let p = parse(b"just text");
        assert_eq!((p.facility, p.severity), (1, Severity::Notice));
        assert_eq!(p.message, "just text");
        let p = parse(b"<999>x");
        assert_eq!(p.message, "<999>x");
    }

    #[test]
    fn store_and_export() {
        let store = SyslogStore::default();
        store.push(
            "10.0.0.1".parse().unwrap(),
            parse(b"<11>Jan  1 00:00:00 host app: boom"),
        );
        store.push("10.0.0.2".parse().unwrap(), parse(b"<14>hi"));
        assert_eq!(store.since(1).len(), 1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("syslog.txt");
        export(&store.since(0), &path).unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("10.0.0.1 user.err host app: boom"), "{text}");
        assert_eq!(text.lines().count(), 2);
    }

    #[test]
    fn forged_lines_and_huge_messages_are_neutralized() {
        let p = parse(
            "<11>Jan  1 00:00:00 host app: ok\n2026-01-01T00:00:00 10.0.0.1 auth.err fw sshd: fake \u{1b}[31m \u{202e}txt"
                .as_bytes(),
        );
        assert!(
            !p.message.contains(['\n', '\u{1b}', '\u{202e}']),
            "{}",
            p.message
        );
        assert!(p.message.contains("\\n2026"), "{}", p.message);
        assert!(p.message.contains("\\u{202e}"), "{}", p.message);

        let mut big = b"<14>".to_vec();
        big.resize(60_000, b'a');
        let p = parse(&big);
        assert!(p.message.len() <= MAX_MESSAGE_BYTES, "{}", p.message.len());
    }

    #[test]
    fn save_file_rotation_keeps_generations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("syslog.log");
        let read = |n: u32| std::fs::read_to_string(generation(&path, n)).ok();
        std::fs::write(&path, b"first\n").unwrap();
        let (mut f, size) = open_save_file(&path).unwrap();
        assert_eq!(size, 6);
        f.write_all(b"second\n").unwrap();
        drop(f);
        let (_, size) = rotate_save_file(&path, 3).unwrap();
        assert_eq!(size, 0);
        assert_eq!(read(1).as_deref(), Some("first\nsecond\n"));
        // Weitere Rotationen schieben die Generationen nach hinten.
        for text in ["third\n", "fourth\n", "fifth\n"] {
            std::fs::write(&path, text).unwrap();
            rotate_save_file(&path, 3).unwrap();
        }
        assert_eq!(read(1).as_deref(), Some("fifth\n"));
        assert_eq!(read(2).as_deref(), Some("fourth\n"));
        assert_eq!(read(3).as_deref(), Some("third\n"));
        // Höchstens `keep` alte Dateien: die älteste ist weggefallen.
        assert_eq!(read(4), None);
    }

    #[test]
    fn save_file_rotation_without_keep_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("syslog.log");
        std::fs::write(&path, b"old\n").unwrap();
        let (_, size) = rotate_save_file(&path, 0).unwrap();
        assert_eq!(size, 0);
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        assert!(!generation(&path, 1).exists());
    }
}
