//! HTTP-File-Server für UEFI-HTTP-Boot, iPXE und Geräte-Provisionierung.
//!
//! * `GET`/`HEAD` mit `Range`-Unterstützung (Resume, Teil-Downloads von Boot-Loadern)
//! * Verzeichnislisten, virtuelle ISO-Mounts und Templates über das gemeinsame [`Vfs`]
//! * `PUT`/`POST`-Upload (standardmäßig aus) ausschließlich in das Upload-Verzeichnis

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::serve::IncomingStream;
use futures_util::{Stream, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::io::ReaderStream;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::security::ClientFilter;
use crate::servers::ServiceKind;
use crate::servers::tftp::human_bytes;
use crate::state::{Direction, SharedState, Transfer};
use crate::vfs::{ClientInfo, Content, DirEntry, Entry, Vfs, VfsError, resolve_upload};

#[derive(Debug, Clone)]
pub struct HttpContext {
    pub vfs: Arc<Vfs>,
    pub upload_dir: PathBuf,
    pub allow_upload: bool,
    pub allow_overwrite: bool,
    /// Höchstgröße eines Uploads in Bytes (`u64::MAX` = unbegrenzt).
    pub max_upload: u64,
    pub filter: ClientFilter,
    pub state: Arc<SharedState>,
}

/// Remote- und lokale Adresse der TCP-Verbindung (lokale für `{{SERVER_IP}}`).
#[derive(Debug, Clone, Copy)]
pub struct ConnInfo {
    pub remote: SocketAddr,
    pub local: SocketAddr,
}

impl Connected<IncomingStream<'_, LimitedListener>> for ConnInfo {
    fn connect_info(stream: IncomingStream<'_, LimitedListener>) -> Self {
        let remote = *stream.remote_addr();
        let local = stream.io().inner.local_addr().unwrap_or(remote);
        Self { remote, local }
    }
}

/// Gleichzeitige Verbindungen insgesamt bzw. je Client-IP.
const MAX_CONNECTIONS: usize = 512;
const MAX_CONNECTIONS_PER_IP: usize = 32;
/// Eine Verbindung, über die so lange nichts gelesen oder geschrieben wird, wird geschlossen
/// (halb gesendete Anfragen, vergessene Keep-Alive-Verbindungen).
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// TCP-Listener mit Obergrenzen, damit ein einzelner Host (z. B. per Slowloris) nicht alle
/// Verbindungen und Dateideskriptoren belegen kann.
pub struct LimitedListener {
    inner: TcpListener,
    slots: Arc<Semaphore>,
    per_ip: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl LimitedListener {
    fn new(inner: TcpListener) -> Self {
        Self {
            inner,
            slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            per_ip: Arc::default(),
        }
    }
}

impl axum::serve::Listener for LimitedListener {
    type Io = LimitedIo;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            // Sind alle Plätze belegt, wartet `accept`, bis eine Verbindung endet.
            let Ok(permit) = self.slots.clone().acquire_owned().await else {
                std::future::pending::<()>().await;
                unreachable!();
            };
            let (stream, addr) = axum::serve::Listener::accept(&mut self.inner).await;
            let ip = crate::security::canonical_ip(addr.ip());
            {
                let mut map = crate::state::lock(&self.per_ip);
                let n = map.entry(ip).or_insert(0);
                if *n >= MAX_CONNECTIONS_PER_IP {
                    drop(map);
                    warn!(target: "http", "{}", crate::trf!(
                        "Verbindung von {addr} abgelehnt: zu viele gleichzeitige Verbindungen",
                        "Connection from {addr} rejected: too many concurrent connections"
                    ));
                    continue;
                }
                *n += 1;
            }
            let io = LimitedIo {
                inner: stream,
                idle: Box::pin(tokio::time::sleep(IDLE_TIMEOUT)),
                _slot: Slot {
                    ip,
                    per_ip: self.per_ip.clone(),
                    _permit: permit,
                },
            };
            return (io, addr);
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// Belegter Verbindungsplatz; wird beim Schließen der Verbindung freigegeben.
struct Slot {
    ip: IpAddr,
    per_ip: Arc<Mutex<HashMap<IpAddr, usize>>>,
    _permit: OwnedSemaphorePermit,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut map = crate::state::lock(&self.per_ip);
        if let Some(n) = map.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                map.remove(&self.ip);
            }
        }
    }
}

/// TCP-Strom mit Leerlauf-Timeout: Jeder gelesene oder geschriebene Bytes setzt ihn zurück.
pub struct LimitedIo {
    inner: TcpStream,
    idle: Pin<Box<tokio::time::Sleep>>,
    _slot: Slot,
}

impl LimitedIo {
    fn progress(&mut self) {
        self.idle
            .as_mut()
            .reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
    }

    fn idle_expired(&mut self, cx: &mut Context<'_>) -> bool {
        self.idle.as_mut().poll(cx).is_ready()
    }
}

fn idle_error() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "idle timeout")
}

impl AsyncRead for LimitedIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        match Pin::new(&mut this.inner).poll_read(cx, buf) {
            Poll::Ready(r) => {
                if buf.filled().len() > before {
                    this.progress();
                }
                Poll::Ready(r)
            }
            Poll::Pending if this.idle_expired(cx) => Poll::Ready(Err(idle_error())),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl AsyncWrite for LimitedIo {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_write(cx, data) {
            Poll::Ready(Ok(n)) => {
                if n > 0 {
                    this.progress();
                }
                Poll::Ready(Ok(n))
            }
            Poll::Ready(e) => Poll::Ready(e),
            Poll::Pending if this.idle_expired(cx) => Poll::Ready(Err(idle_error())),
            Poll::Pending => Poll::Pending,
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

struct Shared {
    ctx: HttpContext,
    token: CancellationToken,
}

pub struct HttpServer {
    listener: TcpListener,
    ctx: HttpContext,
}

impl HttpServer {
    pub async fn bind(addr: SocketAddr, ctx: HttpContext) -> io::Result<Self> {
        Ok(Self {
            listener: TcpListener::bind(addr).await?,
            ctx,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn run(self, token: CancellationToken) {
        let shared = Arc::new(Shared {
            ctx: self.ctx,
            token: token.clone(),
        });
        let app = Router::new().fallback(handle).with_state(shared);
        let shutdown = token.clone();
        let serve = axum::serve(
            LimitedListener::new(self.listener),
            app.into_make_service_with_connect_info::<ConnInfo>(),
        )
        .with_graceful_shutdown(async move { shutdown.cancelled().await });
        // Hängende Verbindungen dürfen den Stopp nicht blockieren.
        tokio::select! {
            r = serve => if let Err(e) = r { warn!(target: "http", "{}", crate::trf!("HTTP-Server beendet mit Fehler: {e}", "HTTP server exited with error: {e}")) },
            _ = async { token.cancelled().await; tokio::time::sleep(std::time::Duration::from_secs(3)).await } => {}
        }
        info!(target: "http", "{}", crate::tr!("HTTP-Server gestoppt", "HTTP server stopped"));
    }
}

fn status(code: StatusCode, msg: &str) -> Response {
    (
        code,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        format!("{} {msg}\n", code.as_u16()),
    )
        .into_response()
}

async fn handle(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(conn): ConnectInfo<ConnInfo>,
    req: Request,
) -> Response {
    let ctx = &shared.ctx;
    if !ctx.filter.is_allowed(conn.remote.ip()) {
        warn!(target: "http", "{}", crate::trf!(
            "{} {} von {} abgelehnt (Client-Filter)",
            "{} {} from {} rejected (client filter)",
            req.method(),
            req.uri().path(),
            conn.remote
        ));
        return status(StatusCode::FORBIDDEN, "Forbidden");
    }
    let Some(path) = percent_decode(req.uri().path()) else {
        return status(StatusCode::BAD_REQUEST, "Bad Request");
    };
    match *req.method() {
        Method::GET | Method::HEAD => {
            serve_get(
                &shared,
                conn,
                &path,
                req.method() == Method::HEAD,
                req.headers(),
            )
            .await
        }
        Method::PUT | Method::POST => serve_upload(&shared, conn, &path, req).await,
        _ => {
            let mut r = status(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
            r.headers_mut().insert(
                header::ALLOW,
                HeaderValue::from_static("GET, HEAD, PUT, POST"),
            );
            r
        }
    }
}

fn vfs_status(e: &VfsError) -> Response {
    match e {
        VfsError::NotFound => status(StatusCode::NOT_FOUND, "Not Found"),
        VfsError::Denied(_) => status(StatusCode::FORBIDDEN, "Forbidden"),
        VfsError::AlreadyExists => status(StatusCode::CONFLICT, "File exists"),
        VfsError::Io(_) => status(StatusCode::INTERNAL_SERVER_ERROR, "I/O error"),
    }
}

async fn serve_get(
    shared: &Shared,
    conn: ConnInfo,
    path: &str,
    head: bool,
    headers: &HeaderMap,
) -> Response {
    let ctx = &shared.ctx;
    let lp = path.escape_debug();
    let client = ClientInfo {
        client_ip: conn.remote.ip(),
        server_ip: conn.local.ip(),
        mac: match conn.remote.ip() {
            IpAddr::V4(v4) => ctx.state.clients.mac_for_ip(v4),
            IpAddr::V6(_) => None,
        },
    };
    let entry = match ctx.vfs.lookup(path, &client) {
        Ok(e) => e,
        Err(e) => {
            warn!(target: "http", "{}", crate::trf!("GET {lp} von {}: {e}", "GET {lp} from {}: {e}", conn.remote.ip()));
            return vfs_status(&e);
        }
    };
    match entry {
        Entry::Dir(list) => {
            if !path.ends_with('/') {
                let mut r = StatusCode::MOVED_PERMANENTLY.into_response();
                // Führende Schrägstriche zusammenfassen: `//boot` würde der Browser sonst als
                // Adresse auf dem Host `boot` lesen (offene Weiterleitung).
                let target = format!("/{}/", path.trim_start_matches('/'));
                if let Ok(v) = HeaderValue::from_str(&percent_encode_path(&target)) {
                    r.headers_mut().insert(header::LOCATION, v);
                }
                return r;
            }
            let html = dir_listing(path, &list);
            (
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                if head { String::new() } else { html },
            )
                .into_response()
        }
        Entry::File(content) => serve_content(shared, conn, path, content, head, headers).await,
    }
}

/// Ergebnis der `Range`-Auswertung.
#[derive(Debug, PartialEq, Eq)]
enum RangeSpec {
    Full,
    Partial { start: u64, end: u64 },
    Unsatisfiable,
}

/// Unterstützt einen einzelnen Bereich (`bytes=a-b`, `bytes=a-`, `bytes=-n`).
/// Mehrfachbereiche werden ignoriert und mit der vollständigen Datei beantwortet.
fn parse_range(value: Option<&str>, len: u64) -> RangeSpec {
    let Some(spec) = value.and_then(|v| v.trim().strip_prefix("bytes=")) else {
        return RangeSpec::Full;
    };
    if spec.contains(',') {
        return RangeSpec::Full;
    }
    let Some((a, b)) = spec.split_once('-') else {
        return RangeSpec::Full;
    };
    let (a, b) = (a.trim(), b.trim());
    let range = match (a.is_empty(), b.is_empty()) {
        (true, false) => match b.parse::<u64>() {
            Ok(0) | Err(_) => return RangeSpec::Unsatisfiable,
            Ok(n) => (len.saturating_sub(n), len.saturating_sub(1)),
        },
        (false, _) => {
            let Ok(start) = a.parse::<u64>() else {
                return RangeSpec::Full;
            };
            let end = if b.is_empty() {
                len.saturating_sub(1)
            } else {
                match b.parse::<u64>() {
                    Ok(e) if e >= start => e.min(len.saturating_sub(1)),
                    _ => return RangeSpec::Full,
                }
            };
            (start, end)
        }
        (true, true) => return RangeSpec::Full,
    };
    if len == 0 || range.0 >= len {
        return RangeSpec::Unsatisfiable;
    }
    RangeSpec::Partial {
        start: range.0,
        end: range.1,
    }
}

async fn serve_content(
    shared: &Shared,
    conn: ConnInfo,
    path: &str,
    content: Content,
    head: bool,
    headers: &HeaderMap,
) -> Response {
    let lp = path.escape_debug();
    let len = content.len;
    let range = parse_range(
        headers.get(header::RANGE).and_then(|v| v.to_str().ok()),
        len,
    );
    let (code, start, count) = match range {
        RangeSpec::Full => (StatusCode::OK, 0, len),
        RangeSpec::Partial { start, end } => (StatusCode::PARTIAL_CONTENT, start, end - start + 1),
        RangeSpec::Unsatisfiable => {
            let mut r = status(StatusCode::RANGE_NOT_SATISFIABLE, "Range Not Satisfiable");
            if let Ok(v) = HeaderValue::from_str(&format!("bytes */{len}")) {
                r.headers_mut().insert(header::CONTENT_RANGE, v);
            }
            return r;
        }
    };

    let mut builder = Response::builder()
        .status(code)
        .header(header::CONTENT_TYPE, mime_for(path))
        .header(header::CONTENT_LENGTH, count)
        .header(header::ACCEPT_RANGES, "bytes");
    if code == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{len}", start, start + count - 1),
        );
    }
    if let Some(m) = content.modified {
        builder = builder.header(header::LAST_MODIFIED, http_date(m));
    }
    if head {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| status(StatusCode::INTERNAL_SERVER_ERROR, "error"));
    }

    let reader = match content.open(start).await {
        Ok(r) => r,
        Err(e) => {
            warn!(target: "http", "{}", crate::trf!("GET {lp}: Datei nicht lesbar: {e}", "GET {lp}: file not readable: {e}"));
            return status(StatusCode::INTERNAL_SERVER_ERROR, "I/O error");
        }
    };
    use tokio::io::AsyncReadExt;
    let reader = reader.take(count);
    info!(
        target: "http",
        "{}",
        crate::trf!(
            "GET {lp} von {} → {} ({}{})",
            "GET {lp} from {} → {} ({}{})",
            conn.remote.ip(),
            code.as_u16(),
            human_bytes(count),
            if code == StatusCode::PARTIAL_CONTENT { crate::trf!(", ab Byte {start}", ", from byte {start}") } else { String::new() }
        )
    );
    let transfer = shared.ctx.state.transfers.begin(
        ServiceKind::Http,
        Direction::Download,
        conn.remote,
        lp.to_string(),
        Some(count),
    );
    let stream = ProgressStream {
        inner: ReaderStream::with_capacity(reader, 64 * 1024),
        transfer,
        token: shared.token.clone(),
        remaining: count,
        done: count == 0,
    };
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| status(StatusCode::INTERNAL_SERVER_ERROR, "error"))
}

/// Zählt gesendete Bytes für die Transfer-Tabelle und bricht beim Server-Stopp ab.
///
/// hyper fragt den Body nach Erreichen der Content-Length nicht mehr ab, sondern
/// verwirft ihn – der Transfer gilt deshalb als erfolgreich, sobald `remaining` 0 ist.
struct ProgressStream<S> {
    inner: S,
    transfer: Arc<Transfer>,
    token: CancellationToken,
    remaining: u64,
    done: bool,
}

impl<S: Stream<Item = io::Result<Bytes>> + Unpin> Stream for ProgressStream<S> {
    type Item = io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.token.is_cancelled() {
            self.done = true;
            self.transfer.finish(Err(crate::tr!(
                "abgebrochen (Server wird beendet)",
                "cancelled (server shutting down)"
            )
            .into()));
            return Poll::Ready(Some(Err(io::Error::other("server shutdown"))));
        }
        let poll = self.inner.poll_next_unpin(cx);
        match &poll {
            Poll::Ready(Some(Ok(chunk))) => {
                let n = chunk.len() as u64;
                self.transfer.add_bytes(n);
                self.remaining = self.remaining.saturating_sub(n);
                if self.remaining == 0 && !self.done {
                    self.done = true;
                    self.transfer.finish(Ok(()));
                }
            }
            Poll::Ready(Some(Err(e))) => {
                self.done = true;
                self.transfer.finish(Err(e.to_string()));
            }
            Poll::Ready(None) => {
                if !self.done {
                    self.done = true;
                    // Vorzeitiges Ende (Datei während des Sendens gekürzt?).
                    let result = if self.remaining == 0 {
                        Ok(())
                    } else {
                        Err(crate::tr!("Datei vorzeitig zu Ende", "file ended prematurely").into())
                    };
                    self.transfer.finish(result);
                }
            }
            Poll::Pending => {}
        }
        poll
    }
}

impl<S> Drop for ProgressStream<S> {
    fn drop(&mut self) {
        if !self.done {
            self.transfer.finish(Err(crate::tr!(
                "Verbindung vom Client getrennt",
                "connection closed by client"
            )
            .into()));
        }
    }
}

async fn serve_upload(shared: &Shared, conn: ConnInfo, path: &str, req: Request) -> Response {
    let lp = path.escape_debug();
    let ctx = &shared.ctx;
    if !ctx.allow_upload {
        warn!(target: "http", "{}", crate::trf!(
            "{} {lp} von {} abgelehnt: Uploads deaktiviert",
            "{} {lp} from {} rejected: uploads disabled",
            req.method(),
            conn.remote.ip()
        ));
        return status(StatusCode::FORBIDDEN, "Uploads disabled");
    }
    let target = match resolve_upload(&ctx.upload_dir, path, ctx.allow_overwrite) {
        Ok(t) => t,
        Err(e) => {
            warn!(target: "http", "{}", crate::trf!("Upload {lp} von {}: {e}", "Upload {lp} from {}: {e}", conn.remote.ip()));
            return vfs_status(&e);
        }
    };
    let existed = target.exists();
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
            warn!(target: "http", "{}", crate::trf!(
                "Upload {lp}: Temporärdatei nicht anlegbar: {e}",
                "Upload {lp}: cannot create temporary file: {e}"
            ));
            return status(StatusCode::INTERNAL_SERVER_ERROR, "I/O error");
        }
    };
    let total = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if total.is_some_and(|t| t > ctx.max_upload) {
        warn!(target: "http", "{}", crate::trf!(
            "Upload {} von {} abgelehnt: größer als die Upload-Grenze",
            "Upload {} from {} rejected: larger than the upload limit",
            path.escape_debug(),
            conn.remote.ip()
        ));
        return status(StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large");
    }
    let transfer = ctx.state.transfers.begin(
        ServiceKind::Http,
        Direction::Upload,
        conn.remote,
        lp.to_string(),
        total,
    );
    info!(target: "http", "{}", crate::trf!(
        "Upload {lp} von {} → {}",
        "Upload {lp} from {} → {}",
        conn.remote.ip(),
        target.display()
    ));

    let result: io::Result<u64> = async {
        let mut file = tokio::io::BufWriter::new(tokio::fs::File::from_std(temp.reopen()?));
        let mut body = req.into_body().into_data_stream();
        let mut written = 0u64;
        loop {
            let chunk = tokio::select! {
                _ = shared.token.cancelled() => return Err(io::Error::other(crate::tr!("Server wird beendet", "server shutting down"))),
                c = body.next() => c,
            };
            let Some(chunk) = chunk else { break };
            let chunk = chunk.map_err(io::Error::other)?;
            if written + chunk.len() as u64 > ctx.max_upload {
                return Err(io::Error::new(
                    io::ErrorKind::FileTooLarge,
                    crate::tr!("Upload-Grenze überschritten", "upload limit exceeded"),
                ));
            }
            file.write_all(&chunk).await?;
            written += chunk.len() as u64;
            transfer.add_bytes(chunk.len() as u64);
        }
        file.flush().await?;
        Ok(written)
    }
    .await;

    let result = result.and_then(|n| {
        let persisted = if ctx.allow_overwrite {
            temp.persist(&target).map(|_| ())
        } else {
            temp.persist_noclobber(&target).map(|_| ())
        };
        persisted.map(|_| n).map_err(|e| e.error)
    });
    match result {
        Ok(n) => {
            info!(target: "http", "{}", crate::trf!("Upload {lp} gespeichert ({})", "Upload {lp} saved ({})", human_bytes(n)));
            transfer.finish(Ok(()));
            if existed {
                StatusCode::NO_CONTENT.into_response()
            } else {
                status(StatusCode::CREATED, "Created")
            }
        }
        Err(e) => {
            warn!(target: "http", "{}", crate::trf!("Upload {lp} fehlgeschlagen: {e}", "Upload {lp} failed: {e}"));
            transfer.finish(Err(e.to_string()));
            if e.kind() == io::ErrorKind::AlreadyExists {
                status(StatusCode::CONFLICT, "File exists")
            } else if e.kind() == io::ErrorKind::FileTooLarge {
                status(StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large")
            } else {
                status(StatusCode::INTERNAL_SERVER_ERROR, "I/O error")
            }
        }
    }
}

fn dir_listing(path: &str, list: &[DirEntry]) -> String {
    let title = html_escape(path);
    let mut rows = String::new();
    if path != "/" {
        rows.push_str("<tr><td><a href=\"../\">../</a></td><td></td><td></td></tr>\n");
    }
    for e in list {
        let name = if e.is_dir {
            format!("{}/", e.name)
        } else {
            e.name.clone()
        };
        let size = if e.is_dir {
            "-".to_string()
        } else {
            human_bytes(e.size)
        };
        let modified = e
            .modified
            .map(|m| {
                chrono::DateTime::<chrono::Local>::from(m)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        rows.push_str(&format!(
            "<tr><td><a href=\"{}\">{}</a></td><td>{}</td><td>{}</td></tr>\n",
            percent_encode_path(&name),
            html_escape(&name),
            size,
            modified
        ));
    }
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>tftp-NG – {title}</title>\
         <style>body{{background:#0f172a;color:#e2e8f0;font:14px monospace;margin:2em}}\
         a{{color:#38bdf8;text-decoration:none}}td{{padding:2px 16px 2px 0}}h1{{font-size:18px}}</style>\
         </head><body><h1>Index of {title}</h1><table>\n{rows}</table></body></html>"
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Dekodiert `%XX`-Sequenzen im Pfad. `None` bei ungültigem Escape oder UTF-8.
pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn percent_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn http_date(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(t)
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

fn mime_for(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "efi" => "application/efi",
        "iso" => "application/x-iso9660-image",
        "txt" | "cfg" | "conf" | "ipxe" | "cnf" | "log" | "sh" | "ks" | "seed" | "preseed" => {
            "text/plain; charset=utf-8"
        }
        "xml" => "application/xml",
        "json" => "application/json",
        "html" | "htm" => "text/html; charset=utf-8",
        "yaml" | "yml" => "application/yaml",
        "gz" | "tgz" => "application/gzip",
        "xz" => "application/x-xz",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range(None, 100), RangeSpec::Full);
        assert_eq!(
            parse_range(Some("bytes=0-9"), 100),
            RangeSpec::Partial { start: 0, end: 9 }
        );
        assert_eq!(
            parse_range(Some("bytes=90-"), 100),
            RangeSpec::Partial { start: 90, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=-10"), 100),
            RangeSpec::Partial { start: 90, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=50-500"), 100),
            RangeSpec::Partial { start: 50, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=100-"), 100),
            RangeSpec::Unsatisfiable
        );
        assert_eq!(parse_range(Some("bytes=0-1,5-6"), 100), RangeSpec::Full);
        assert_eq!(parse_range(Some("items=0-1"), 100), RangeSpec::Full);
        assert_eq!(parse_range(Some("bytes=-0"), 100), RangeSpec::Unsatisfiable);
    }

    #[test]
    fn percent_coding() {
        assert_eq!(
            percent_decode("/a%20b/%C3%A4.txt").as_deref(),
            Some("/a b/ä.txt")
        );
        assert_eq!(percent_decode("/%2e%2e/x").as_deref(), Some("/../x"));
        assert!(percent_decode("/%zz").is_none());
        assert_eq!(percent_encode_path("/a b/ä"), "/a%20b/%C3%A4");
    }

    #[test]
    fn listing_escapes_names() {
        let html = dir_listing(
            "/",
            &[DirEntry {
                name: "<x>".into(),
                is_dir: false,
                size: 1,
                modified: None,
            }],
        );
        assert!(html.contains("&lt;x&gt;"));
        assert!(!html.contains("<x>"));
    }
}
