//! End-to-End-Tests des HTTP-Servers (inkl. ISO-Mount und Templates).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use tftp_ng::config::TemplateRule;
use tftp_ng::security::ClientFilter;
use tftp_ng::servers::http::{HttpContext, HttpServer};
use tftp_ng::state::SharedState;
use tftp_ng::vfs::Vfs;
use tftp_ng::vfs::iso::testutil::build_test_iso;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

struct Harness {
    _dir: tempfile::TempDir,
    state: Arc<SharedState>,
    root: PathBuf,
    addr: SocketAddr,
    token: CancellationToken,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

const KERNEL_LEN: usize = 10_000;

fn kernel() -> Vec<u8> {
    (0..KERNEL_LEN).map(|i| (i % 253) as u8).collect()
}

async fn start(allow_upload: bool) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(root.join("efi/boot")).unwrap();
    std::fs::create_dir_all(root.join("templates")).unwrap();
    std::fs::write(root.join("efi/boot/bootx64.efi"), b"0123456789abcdef").unwrap();
    std::fs::write(
        root.join("templates/phone.xml"),
        b"<srv>{{SERVER_IP}}</srv><cli>{{CLIENT_IP}}</cli><m>{{CLIENT_MAC}}</m>",
    )
    .unwrap();
    build_test_iso(&root.join("Ubuntu.iso"), b"readme", &kernel());

    let state = SharedState::new();
    let rules = vec![TemplateRule {
        pattern: "sep*.cnf.xml".into(),
        template: "templates/phone.xml".into(),
    }];
    let (vfs, warnings) = Vfs::new(&root, &[PathBuf::from("Ubuntu.iso")], rules).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let ctx = HttpContext {
        vfs: Arc::new(vfs),
        upload_dir: root.join("uploads"),
        allow_upload,
        allow_overwrite: false,
        max_upload: 200_000,
        filter: ClientFilter::default(),
        state: state.clone(),
    };
    let server = HttpServer::bind("127.0.0.1:0".parse().unwrap(), ctx)
        .await
        .unwrap();
    let addr = server.local_addr().unwrap();
    let token = CancellationToken::new();
    tokio::spawn(server.run(token.clone()));
    Harness {
        _dir: dir,
        state,
        root,
        addr,
        token,
    }
}

struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

async fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra: &[(&str, &str)],
    body: &[u8],
) -> Resp {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n");
    for (k, v) in extra {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    s.write_all(body).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("kein Header-Ende");
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        })
        .collect();
    Resp {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

async fn get(addr: SocketAddr, path: &str) -> Resp {
    request(addr, "GET", path, &[], b"").await
}

#[tokio::test]
async fn get_head_and_range() {
    let h = start(false).await;
    let r = get(h.addr, "/efi/boot/bootx64.efi").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.body, b"0123456789abcdef");
    assert_eq!(r.header("content-type"), Some("application/efi"));
    assert_eq!(r.header("accept-ranges"), Some("bytes"));

    let r = request(h.addr, "HEAD", "/efi/boot/bootx64.efi", &[], b"").await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-length"), Some("16"));
    assert!(r.body.is_empty());

    let r = request(
        h.addr,
        "GET",
        "/EFI/BOOT/BOOTX64.EFI",
        &[("Range", "bytes=10-")],
        b"",
    )
    .await;
    assert_eq!(r.status, 206);
    assert_eq!(r.body, b"abcdef");
    assert_eq!(r.header("content-range"), Some("bytes 10-15/16"));

    let r = request(
        h.addr,
        "GET",
        "/efi/boot/bootx64.efi",
        &[("Range", "bytes=99-")],
        b"",
    )
    .await;
    assert_eq!(r.status, 416);

    // Vollständig ausgelieferte Downloads müssen als erfolgreich gelten (Regression:
    // hyper verwirft den Body nach Erreichen der Content-Length ohne letzten Poll).
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let transfers = h.state.transfers.snapshot();
    assert_eq!(transfers.len(), 2);
    assert!(
        transfers.iter().all(|t| t.result == Some(Ok(()))),
        "{transfers:?}"
    );
}

#[tokio::test]
async fn not_found_and_traversal() {
    let h = start(false).await;
    assert_eq!(get(h.addr, "/nope").await.status, 404);
    assert_eq!(get(h.addr, "/%2e%2e/secret").await.status, 403);
    assert_eq!(get(h.addr, "/efi/..%5c..%5csecret").await.status, 403);
    assert_eq!(get(h.addr, "/bad%zz").await.status, 400);
}

#[tokio::test]
async fn directory_listing_and_redirect() {
    let h = start(false).await;
    let r = get(h.addr, "/efi").await;
    assert_eq!(r.status, 301);
    assert_eq!(r.header("location"), Some("/efi/"));
    let r = get(h.addr, "/").await;
    assert_eq!(r.status, 200);
    let html = String::from_utf8(r.body).unwrap();
    assert!(
        html.contains("href=\"iso/\""),
        "virtueller ISO-Ordner fehlt: {html}"
    );
    assert!(html.contains("efi/"));
}

#[tokio::test]
async fn iso_mount_serves_files_without_extraction() {
    let h = start(false).await;
    let r = get(h.addr, "/iso/ubuntu/boot/vmlinuz").await;
    assert_eq!(r.status, 200);
    assert!(r.body == kernel());
    let r = request(
        h.addr,
        "GET",
        "/iso/ubuntu/boot/vmlinuz",
        &[("Range", "bytes=-100")],
        b"",
    )
    .await;
    assert_eq!(r.status, 206);
    assert_eq!(r.body, &kernel()[KERNEL_LEN - 100..]);
    assert_eq!(get(h.addr, "/iso/ubuntu/readme.txt").await.body, b"readme");
    let listing = String::from_utf8(get(h.addr, "/iso/").await.body).unwrap();
    assert!(listing.contains("ubuntu/"));
}

#[tokio::test]
async fn template_rendering_with_server_and_client_ip() {
    let h = start(false).await;
    let r = get(h.addr, "/SEP001122AABBCC.cnf.xml").await;
    assert_eq!(r.status, 200);
    assert_eq!(
        String::from_utf8(r.body).unwrap(),
        "<srv>127.0.0.1</srv><cli>127.0.0.1</cli><m>00:11:22:aa:bb:cc</m>"
    );
}

#[tokio::test]
async fn uploads_disabled_by_default() {
    let h = start(false).await;
    assert_eq!(
        request(h.addr, "PUT", "/x.bin", &[], b"data").await.status,
        403
    );
    assert!(!h.root.join("uploads/x.bin").exists());
}

#[tokio::test]
async fn uploads_go_to_jail() {
    let h = start(true).await;
    let r = request(h.addr, "PUT", "/efi/boot/bootx64.efi", &[], b"evil").await;
    assert_eq!(r.status, 201);
    assert_eq!(
        std::fs::read(h.root.join("efi/boot/bootx64.efi")).unwrap(),
        b"0123456789abcdef"
    );
    assert_eq!(
        std::fs::read(h.root.join("uploads/efi/boot/bootx64.efi")).unwrap(),
        b"evil"
    );
    assert_eq!(
        request(h.addr, "PUT", "/efi/boot/bootx64.efi", &[], b"again")
            .await
            .status,
        409
    );
    assert_eq!(
        request(h.addr, "POST", "/%2e%2e/x", &[], b"x").await.status,
        403
    );
    // Größer als die Upload-Grenze (200 000 Bytes): 413, bevor der Body gelesen wird. Nur die
    // Header senden – ein mitgeschickter Body würde beim Schließen einen Reset auslösen.
    let mut s = TcpStream::connect(h.addr).await.unwrap();
    s.write_all(
        b"PUT /big.bin HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Length: 200001\r\n\r\n",
    )
    .await
    .unwrap();
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw).await;
    let head = String::from_utf8_lossy(&raw);
    assert!(head.starts_with("HTTP/1.1 413"), "{head}");
    assert!(!h.root.join("uploads/big.bin").exists());
}

#[tokio::test]
async fn one_host_cannot_take_all_connections() {
    let h = start(false).await;
    // 32 offene Verbindungen ohne Anfrage (wie bei Slowloris) belegen das Kontingent der IP.
    let mut held = Vec::new();
    for _ in 0..32 {
        held.push(TcpStream::connect(h.addr).await.unwrap());
    }
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    // Die 33. wird angenommen und sofort geschlossen: keine Antwort, sondern EOF.
    let mut extra = TcpStream::connect(h.addr).await.unwrap();
    let _ = extra
        .write_all(b"GET /efi/ HTTP/1.1\r\nHost: x\r\n\r\n")
        .await;
    let mut buf = Vec::new();
    let n = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        extra.read_to_end(&mut buf),
    )
    .await
    .expect("Verbindung muss geschlossen werden")
    .unwrap_or(0);
    assert_eq!(n, 0, "{}", String::from_utf8_lossy(&buf));
    // Wird eine Verbindung frei, kommt die IP wieder an die Reihe.
    held.pop();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(request(h.addr, "GET", "/efi/", &[], b"").await.status, 200);
}

#[tokio::test]
async fn directory_redirect_stays_on_this_host() {
    let h = start(false).await;
    // `//efi` darf nicht zu `Location: //efi/` werden (Browser: Host "efi").
    let r = request(h.addr, "GET", "//efi", &[], b"").await;
    assert_eq!(r.status, 301);
    assert_eq!(r.header("location"), Some("/efi/"));
    let r = request(h.addr, "GET", "/efi", &[], b"").await;
    assert_eq!(r.header("location"), Some("/efi/"));
}
