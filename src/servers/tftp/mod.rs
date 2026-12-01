//! TFTP-Server: RFC 1350, Option-Negotiation (RFC 2347–2349), `windowsize` (RFC 7440),
//! Read-Only als Standard und Write-Jail für Uploads.

pub mod client;
pub mod options;
pub mod packet;
pub mod transfer;

use std::collections::HashSet;
use std::io::Cursor;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::BufWriter;
use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::config::TftpConfig;
use crate::security::ClientFilter;
use crate::servers::ServiceKind;
use crate::state::{Direction, SharedState, lock};
use crate::vfs::{BoxReader, ClientInfo, Vfs, VfsError, resolve_upload};
use options::{Limits, negotiate};
use packet::{ErrorCode, Mode, Packet, Request, encode_ack, encode_error, encode_oack};
use transfer::{
    NetasciiDecoder, Params, TransferError, dally, receive_stream, send_stream, to_netascii,
};

/// netascii-Dateien werden zur Umwandlung komplett geladen – daher begrenzt.
const MAX_NETASCII_SIZE: u64 = 32 * 1024 * 1024;

/// Gleichzeitige Transfers insgesamt bzw. je Client-IP. Ein PXE-Client braucht ein bis zwei;
/// die Grenzen verhindern, dass ein einzelner Host Sockets und Speicher aufbraucht.
const MAX_SESSIONS: usize = 256;
const MAX_SESSIONS_PER_IP: usize = 8;

#[derive(Debug, Clone)]
pub struct TftpContext {
    pub cfg: TftpConfig,
    pub vfs: Arc<Vfs>,
    pub upload_dir: PathBuf,
    pub allow_overwrite: bool,
    /// Höchstgröße eines Uploads in Bytes (`u64::MAX` = unbegrenzt).
    pub max_upload: u64,
    pub filter: ClientFilter,
    pub state: Arc<SharedState>,
}

impl TftpContext {
    fn limits(&self) -> Limits {
        Limits {
            max_blksize: self.cfg.max_blksize,
            max_windowsize: self.cfg.max_windowsize,
            default_timeout: Duration::from_secs(u64::from(self.cfg.timeout_secs.max(1))),
        }
    }
}

pub struct TftpServer {
    socket: UdpSocket,
    ctx: Arc<TftpContext>,
    active: Arc<Mutex<HashSet<SocketAddr>>>,
}

impl TftpServer {
    pub async fn bind(addr: SocketAddr, ctx: TftpContext) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(addr).await?;
        Ok(Self {
            socket,
            ctx: Arc::new(ctx),
            active: Arc::default(),
        })
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub async fn run(self, token: CancellationToken) {
        let mut buf = vec![0u8; 65536];
        let bind_ip = self
            .socket
            .local_addr()
            .map(|a| a.ip())
            .unwrap_or(IpAddr::from([0, 0, 0, 0]));
        loop {
            let (n, peer) = tokio::select! {
                _ = token.cancelled() => break,
                r = self.socket.recv_from(&mut buf) => match r {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
                    Err(e) => {
                        warn!(target: "tftp", "{}", crate::trf!("Empfangsfehler: {e}", "Receive error: {e}"));
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                },
            };
            self.dispatch(&buf[..n], peer, bind_ip, &token).await;
        }
        info!(target: "tftp", "{}", crate::tr!("TFTP-Server gestoppt", "TFTP server stopped"));
    }

    async fn dispatch(
        &self,
        raw: &[u8],
        peer: SocketAddr,
        bind_ip: IpAddr,
        token: &CancellationToken,
    ) {
        // Gesperrte Hosts bekommen höchstens ein "Access denied", nie eine andere Antwort.
        let allowed = self.ctx.filter.is_allowed(peer.ip());
        let (req, write) = match Packet::parse(raw) {
            Ok(Packet::Rrq(r)) => (r, false),
            Ok(Packet::Wrq(r)) => (r, true),
            Ok(other) => {
                debug!(target: "tftp", "{}", crate::trf!(
                    "Unerwartetes Paket von {peer} auf dem Server-Port: {other:?}",
                    "Unexpected packet from {peer} on the server port: {other:?}"
                ));
                return;
            }
            Err(_) if !allowed => return,
            Err(e) => {
                warn!(target: "tftp", "{}", crate::trf!("Ungültige Anfrage von {peer}: {e}", "Invalid request from {peer}: {e}"));
                let _ = self
                    .socket
                    .send_to(&encode_error(ErrorCode::IllegalOperation, e.0), peer)
                    .await;
                return;
            }
        };

        if !allowed {
            warn!(target: "tftp", "{}", crate::trf!(
                "Anfrage von {peer} abgelehnt (Client-Filter): {}",
                "Request from {peer} rejected (client filter): {}",
                req.filename.escape_debug()
            ));
            let _ = self
                .socket
                .send_to(
                    &encode_error(ErrorCode::AccessViolation, "Access denied"),
                    peer,
                )
                .await;
            return;
        }

        // Der Lock darf nicht über ein `await` gehalten werden – erst entscheiden, dann senden.
        let busy = {
            let mut active = lock(&self.active);
            // Wiederholte RRQ/WRQ desselben Clients (z. B. OACK verloren) nicht doppelt bedienen.
            if active.contains(&peer) {
                debug!(target: "tftp", "{}", crate::trf!("Doppelte Anfrage von {peer} ignoriert", "Duplicate request from {peer} ignored"));
                return;
            }
            let per_ip = active.iter().filter(|a| a.ip() == peer.ip()).count();
            let busy = active.len() >= MAX_SESSIONS || per_ip >= MAX_SESSIONS_PER_IP;
            if !busy {
                active.insert(peer);
            }
            busy
        };
        if busy {
            warn!(target: "tftp", "{}", crate::trf!(
                "Anfrage von {peer} abgelehnt: zu viele gleichzeitige Transfers",
                "Request from {peer} rejected: too many concurrent transfers"
            ));
            let _ = self
                .socket
                .send_to(&encode_error(ErrorCode::Undefined, "Server busy"), peer)
                .await;
            return;
        }

        let ctx = self.ctx.clone();
        let active = self.active.clone();
        let token = token.child_token();
        tokio::spawn(async move {
            session(&ctx, peer, req, write, bind_ip, &token).await;
            lock(&active).remove(&peer);
        });
    }
}

async fn session(
    ctx: &TftpContext,
    peer: SocketAddr,
    req: Request,
    write: bool,
    bind_ip: IpAddr,
    token: &CancellationToken,
) {
    // Eigener Socket pro Transfer (neue TID, RFC 1350); `connect` filtert fremde Pakete.
    let sock = match UdpSocket::bind(SocketAddr::new(bind_ip, 0)).await {
        Ok(s) => s,
        Err(e) => {
            warn!(target: "tftp", "{}", crate::trf!("Kein Transfer-Socket für {peer}: {e}", "No transfer socket for {peer}: {e}"));
            return;
        }
    };
    if let Err(e) = sock.connect(peer).await {
        warn!(target: "tftp", "{}", crate::trf!("Verbindung zu {peer} fehlgeschlagen: {e}", "Connection to {peer} failed: {e}"));
        return;
    }
    let server_ip = sock.local_addr().map(|a| a.ip()).unwrap_or(bind_ip);
    if write {
        write_session(ctx, &sock, peer, req, token).await;
    } else {
        read_session(ctx, &sock, peer, server_ip, req, token).await;
    }
}

fn vfs_reply(e: &VfsError) -> Vec<u8> {
    match e {
        VfsError::NotFound => encode_error(ErrorCode::FileNotFound, "File not found"),
        VfsError::Denied(_) => encode_error(ErrorCode::AccessViolation, "Access violation"),
        VfsError::AlreadyExists => encode_error(ErrorCode::FileExists, "File already exists"),
        VfsError::Io(io) if io.kind() == std::io::ErrorKind::StorageFull => {
            encode_error(ErrorCode::DiskFull, "Disk full")
        }
        VfsError::Io(_) => encode_error(ErrorCode::Undefined, "I/O error"),
    }
}

fn format_rate(bytes: u64, elapsed: Duration) -> String {
    let secs = elapsed.as_secs_f64().max(0.001);
    format!(
        "{} in {:.2} s ({}/s)",
        human_bytes(bytes),
        secs,
        human_bytes((bytes as f64 / secs) as u64)
    )
}

/// Menschenlesbare Byte-Angabe (binäre Präfixe).
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

async fn read_session(
    ctx: &TftpContext,
    sock: &UdpSocket,
    peer: SocketAddr,
    server_ip: IpAddr,
    req: Request,
    token: &CancellationToken,
) {
    let client = ClientInfo {
        client_ip: peer.ip(),
        server_ip,
        mac: match peer.ip() {
            IpAddr::V4(v4) => ctx.state.clients.mac_for_ip(v4),
            IpAddr::V6(_) => None,
        },
    };
    let content = match ctx.vfs.lookup_file(&req.filename, &client) {
        Ok(c) => c,
        Err(e) => {
            warn!(target: "tftp", "{}", crate::trf!("RRQ {} von {peer}: {e}", "RRQ {} from {peer}: {e}", req.filename.escape_debug()));
            let _ = sock.send(&vfs_reply(&e)).await;
            return;
        }
    };

    let opened: std::io::Result<(BoxReader, u64)> = async {
        if req.mode == Mode::NetAscii {
            let data = to_netascii(&content.read_all(MAX_NETASCII_SIZE).await?);
            let len = data.len() as u64;
            Ok((Box::new(Cursor::new(data)) as BoxReader, len))
        } else {
            Ok((content.open(0).await?, content.len))
        }
    }
    .await;
    let (mut reader, len) = match opened {
        Ok(v) => v,
        Err(e) => {
            warn!(target: "tftp", "{}", crate::trf!(
                "RRQ {} von {peer}: Datei nicht lesbar: {e}",
                "RRQ {} from {peer}: file not readable: {e}",
                req.filename.escape_debug()
            ));
            let _ = sock
                .send(&encode_error(ErrorCode::Undefined, "I/O error"))
                .await;
            return;
        }
    };

    let neg = negotiate(&req.options, &ctx.limits(), Some(len));
    info!(
        target: "tftp",
        "{}",
        crate::trf!(
            "RRQ {} von {peer} ({}, blksize={}, windowsize={}{})",
            "RRQ {} from {peer} ({}, blksize={}, windowsize={}{})",
            req.filename.escape_debug(),
            human_bytes(len),
            neg.blksize,
            neg.windowsize,
            if content.kind == crate::vfs::ContentKind::Template { crate::tr!(", Template", ", template") } else { "" }
        )
    );

    let transfer = ctx.state.transfers.begin(
        ServiceKind::Tftp,
        Direction::Download,
        peer,
        req.filename.escape_debug().to_string(),
        Some(len),
    );
    let params = Params {
        blksize: neg.blksize,
        windowsize: neg.windowsize,
        timeout: neg.timeout,
        retries: ctx.cfg.retries,
        max_bytes: u64::MAX,
    };
    let oack = (!neg.oack.is_empty()).then(|| encode_oack(&neg.oack));
    let started = Instant::now();
    let result = send_stream(
        sock,
        &mut reader,
        &params,
        oack.as_deref(),
        &|n| transfer.add_bytes(n),
        token,
    )
    .await;
    if let Err(e) = &result
        && is_size_probe(e, oack.is_some(), transfer.bytes())
    {
        info!(
            target: "tftp",
            "{}",
            crate::trf!(
                "RRQ {} von {peer}: Größenabfrage beendet (Client bricht nach OACK ab, typisch für UEFI-PXE; die Datei wird gleich erneut angefordert)",
                "RRQ {} from {peer}: size query finished (client aborts after OACK, typical for UEFI PXE; the file will be requested again shortly)",
                req.filename.escape_debug()
            )
        );
        transfer.finish(Ok(()));
        return;
    }
    finish(
        &transfer,
        sock,
        peer,
        &req.filename.escape_debug().to_string(),
        crate::tr!("gesendet", "sent to"),
        started,
        result,
    )
    .await;
}

/// UEFI-Firmware fragt Dateien oft zuerst nur mit `tsize` an und bricht nach der OACK mit
/// ERROR 8 (Option-Verhandlung abgelehnt) ab. Das ist kein Fehler, sondern eine Größenabfrage.
fn is_size_probe(e: &TransferError, oack_sent: bool, bytes_sent: u64) -> bool {
    oack_sent && bytes_sent == 0 && matches!(e, TransferError::Peer { code: 8, .. })
}

async fn write_session(
    ctx: &TftpContext,
    sock: &UdpSocket,
    peer: SocketAddr,
    req: Request,
    token: &CancellationToken,
) {
    if !ctx.cfg.allow_write {
        warn!(target: "tftp", "{}", crate::trf!(
            "WRQ {} von {peer} abgelehnt: Server ist read-only",
            "WRQ {} from {peer} rejected: server is read-only",
            req.filename.escape_debug()
        ));
        let _ = sock
            .send(&encode_error(
                ErrorCode::AccessViolation,
                "Write access disabled",
            ))
            .await;
        return;
    }
    let target = match resolve_upload(&ctx.upload_dir, &req.filename, ctx.allow_overwrite) {
        Ok(t) => t,
        Err(e) => {
            warn!(target: "tftp", "{}", crate::trf!("WRQ {} von {peer}: {e}", "WRQ {} from {peer}: {e}", req.filename.escape_debug()));
            let _ = sock.send(&vfs_reply(&e)).await;
            return;
        }
    };
    let parent = target
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.upload_dir.clone());
    let temp = match tempfile::Builder::new()
        .prefix(".tftp-ng-")
        .suffix(".part")
        .tempfile_in(&parent)
    {
        Ok(t) => t,
        Err(e) => {
            warn!(target: "tftp", "{}", crate::trf!(
                "WRQ {} von {peer}: Temporärdatei nicht anlegbar: {e}",
                "WRQ {} from {peer}: cannot create temporary file: {e}",
                req.filename.escape_debug()
            ));
            let _ = sock
                .send(&encode_error(ErrorCode::Undefined, "I/O error"))
                .await;
            return;
        }
    };
    let file = match temp.reopen() {
        Ok(f) => tokio::fs::File::from_std(f),
        Err(e) => {
            warn!(target: "tftp", "WRQ {}: {e}", req.filename.escape_debug());
            return;
        }
    };

    let neg = negotiate(&req.options, &ctx.limits(), None);
    if neg.tsize.is_some_and(|t| t > ctx.max_upload) {
        warn!(target: "tftp", "{}", crate::trf!(
            "WRQ {} von {peer} abgelehnt: angekündigte Größe über der Upload-Grenze",
            "WRQ {} from {peer} rejected: announced size exceeds the upload limit",
            req.filename.escape_debug()
        ));
        let _ = sock
            .send(&encode_error(ErrorCode::DiskFull, "File too large"))
            .await;
        return;
    }
    info!(
        target: "tftp",
        "{}",
        crate::trf!(
            "WRQ {} von {peer} → {} (blksize={}, windowsize={})",
            "WRQ {} from {peer} → {} (blksize={}, windowsize={})",
            req.filename.escape_debug(),
            target.display(),
            neg.blksize,
            neg.windowsize
        )
    );
    let initial = if neg.oack.is_empty() {
        encode_ack(0).to_vec()
    } else {
        encode_oack(&neg.oack)
    };
    let transfer = ctx.state.transfers.begin(
        ServiceKind::Tftp,
        Direction::Upload,
        peer,
        req.filename.escape_debug().to_string(),
        neg.tsize,
    );
    let params = Params {
        blksize: neg.blksize,
        windowsize: neg.windowsize,
        timeout: neg.timeout,
        retries: ctx.cfg.retries,
        max_bytes: ctx.max_upload,
    };
    let mut writer = BufWriter::new(file);
    let mut decoder = (req.mode == Mode::NetAscii).then(NetasciiDecoder::default);
    let started = Instant::now();
    let received = receive_stream(
        sock,
        &mut writer,
        &params,
        Some(initial),
        None,
        decoder.as_mut(),
        &|n| transfer.add_bytes(n),
        token,
    )
    .await;
    drop(writer);

    let result = match received {
        Ok(r) => {
            let persisted = if ctx.allow_overwrite {
                temp.persist(&target).map(|_| ())
            } else {
                temp.persist_noclobber(&target).map(|_| ())
            };
            match persisted {
                Ok(()) => {
                    // Erst nach dem Speichern auf eine evtl. Wiederholung des letzten Blocks warten.
                    dally(sock, r.last_block, params.timeout, token).await;
                    Ok(r.bytes)
                }
                Err(e) => Err(TransferError::Io(e.error)),
            }
        }
        Err(e) => Err(e),
    };
    finish(
        &transfer,
        sock,
        peer,
        &req.filename.escape_debug().to_string(),
        crate::tr!("empfangen", "received from"),
        started,
        result,
    )
    .await;
}

async fn finish(
    transfer: &crate::state::Transfer,
    sock: &UdpSocket,
    peer: SocketAddr,
    file: &str,
    verb: &str,
    started: Instant,
    result: Result<u64, TransferError>,
) {
    match result {
        Ok(bytes) => {
            info!(target: "tftp", "{}", crate::trf!(
                "{file} an/von {peer} {verb}: {}",
                "{file} {verb} {peer}: {}",
                format_rate(bytes, started.elapsed())
            ));
            transfer.finish(Ok(()));
        }
        Err(e) => {
            warn!(target: "tftp", "{}", crate::trf!(
                "Transfer {file} mit {peer} fehlgeschlagen: {e}",
                "Transfer of {file} with {peer} failed: {e}"
            ));
            if let Some(reply) = e.reply() {
                let _ = sock.send(&reply).await;
            }
            transfer.finish(Err(e.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_8_after_oack_is_a_size_probe() {
        let abort = |code| TransferError::Peer {
            code,
            message: "User aborted the transfer".into(),
        };
        assert!(is_size_probe(&abort(8), true, 0));
        assert!(
            !is_size_probe(&abort(8), false, 0),
            "ohne OACK keine Größenabfrage"
        );
        assert!(
            !is_size_probe(&abort(8), true, 512),
            "Abbruch mitten im Transfer bleibt ein Fehler"
        );
        assert!(!is_size_probe(&abort(0), true, 0));
        assert!(!is_size_probe(&TransferError::Timeout, true, 0));
    }

    #[test]
    fn human_readable_sizes() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MiB");
    }
}
