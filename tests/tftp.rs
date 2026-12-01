//! End-to-End-Tests des TFTP-Servers über Loopback.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tftp_ng::config::TftpConfig;
use tftp_ng::security::ClientFilter;
use tftp_ng::servers::tftp::client::{self, ClientOptions};
use tftp_ng::servers::tftp::transfer::TransferError;
use tftp_ng::servers::tftp::{TftpContext, TftpServer};
use tftp_ng::state::SharedState;
use tftp_ng::vfs::Vfs;
use tokio_util::sync::CancellationToken;

struct Harness {
    dir: tempfile::TempDir,
    addr: SocketAddr,
    state: Arc<SharedState>,
    token: CancellationToken,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

impl Harness {
    fn root(&self) -> std::path::PathBuf {
        self.dir.path().join("root")
    }
}

async fn start(allow_write: bool, filter: ClientFilter, prepare: impl FnOnce(&Path)) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    prepare(&root);
    let (vfs, _) = Vfs::new(&root, &[], vec![]).unwrap();
    let state = SharedState::new();
    let ctx = TftpContext {
        cfg: TftpConfig {
            allow_write,
            timeout_secs: 1,
            retries: 3,
            ..TftpConfig::default()
        },
        vfs: Arc::new(vfs),
        upload_dir: root.join("uploads"),
        allow_overwrite: false,
        max_upload: UPLOAD_LIMIT,
        filter,
        state: state.clone(),
    };
    let server = TftpServer::bind("127.0.0.1:0".parse().unwrap(), ctx)
        .await
        .unwrap();
    let addr = server.local_addr().unwrap();
    let token = CancellationToken::new();
    tokio::spawn(server.run(token.clone()));
    Harness {
        dir,
        addr,
        state,
        token,
    }
}

const UPLOAD_LIMIT: u64 = 1_000_000;

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 256) as u8).collect()
}

fn opts() -> ClientOptions {
    ClientOptions {
        timeout: Duration::from_secs(1),
        ..ClientOptions::default()
    }
}

#[tokio::test]
async fn rrq_without_options() {
    let data = pattern(1500);
    let d = data.clone();
    let h = start(false, ClientFilter::default(), move |root| {
        std::fs::write(root.join("small.bin"), d).unwrap()
    })
    .await;
    let dl = client::download(h.addr, "small.bin", &opts())
        .await
        .unwrap();
    assert_eq!(dl.data, data);
    assert_eq!(dl.blksize, 512);
}

#[tokio::test]
async fn rrq_exact_multiple_of_blksize_sends_empty_final_block() {
    let data = pattern(1024);
    let d = data.clone();
    let h = start(false, ClientFilter::default(), move |root| {
        std::fs::write(root.join("even.bin"), d).unwrap()
    })
    .await;
    let dl = client::download(h.addr, "even.bin", &opts()).await.unwrap();
    assert_eq!(dl.data, data);

    let empty = start(false, ClientFilter::default(), |root| {
        std::fs::write(root.join("empty"), b"").unwrap()
    })
    .await;
    assert!(
        client::download(empty.addr, "empty", &opts())
            .await
            .unwrap()
            .data
            .is_empty()
    );
}

#[tokio::test]
async fn rrq_with_blksize_windowsize_and_tsize() {
    // > 65535 Blöcke à 8 Byte würden den Blockzähler überlaufen lassen; hier reichen 3 MiB
    // mit blksize 1428 und windowsize 16 für einen realistischen Durchlauf.
    let data = pattern(3 * 1024 * 1024 + 17);
    let d = data.clone();
    let h = start(false, ClientFilter::default(), move |root| {
        std::fs::create_dir_all(root.join("images")).unwrap();
        std::fs::write(root.join("images/boot.wim"), d).unwrap()
    })
    .await;
    let o = ClientOptions {
        blksize: Some(1428),
        windowsize: Some(16),
        tsize: true,
        ..opts()
    };
    let dl = client::download(h.addr, "\\images\\BOOT.wim", &o)
        .await
        .unwrap();
    assert_eq!(dl.blksize, 1428);
    assert_eq!(dl.windowsize, 16);
    assert_eq!(dl.tsize, Some(data.len() as u64));
    assert!(dl.data == data, "Inhalt weicht ab");

    tokio::time::sleep(Duration::from_millis(50)).await;
    let t = &h.state.transfers.snapshot()[0];
    assert_eq!(t.bytes, data.len() as u64);
    assert_eq!(t.result, Some(Ok(())));
}

#[tokio::test]
async fn block_counter_rolls_over() {
    // 70 000 Blöcke à 8 Byte → Blocknummer läuft über 65535 hinaus.
    let data = pattern(8 * 70_000 + 3);
    let d = data.clone();
    let h = start(false, ClientFilter::default(), move |root| {
        std::fs::write(root.join("big"), d).unwrap()
    })
    .await;
    let o = ClientOptions {
        blksize: Some(8),
        windowsize: Some(64),
        ..opts()
    };
    assert!(client::download(h.addr, "big", &o).await.unwrap().data == data);
}

#[tokio::test]
async fn missing_file_and_traversal() {
    let h = start(false, ClientFilter::default(), |root| {
        std::fs::write(root.parent().unwrap().join("secret.txt"), b"geheim").unwrap()
    })
    .await;
    match client::download(h.addr, "nope.bin", &opts()).await {
        Err(TransferError::Peer { code: 1, .. }) => {}
        other => panic!("{other:?}"),
    }
    for evil in [
        "../secret.txt",
        "..\\secret.txt",
        "sub/../../secret.txt",
        "C:\\Windows\\win.ini",
    ] {
        match client::download(h.addr, evil, &opts()).await {
            Err(TransferError::Peer { code: 2, .. }) => {}
            other => panic!("{evil}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn wrq_is_denied_in_read_only_mode() {
    let h = start(false, ClientFilter::default(), |_| {}).await;
    match client::upload(h.addr, "fw.bin", b"data", &opts()).await {
        Err(TransferError::Peer { code: 2, .. }) => {}
        other => panic!("{other:?}"),
    }
    assert!(!h.root().join("fw.bin").exists());
    assert!(!h.root().join("uploads/fw.bin").exists());
}

#[tokio::test]
async fn wrq_lands_in_upload_jail_and_never_overwrites_root() {
    let h = start(true, ClientFilter::default(), |root| {
        std::fs::write(root.join("pxelinux.0"), b"original").unwrap()
    })
    .await;
    let payload = pattern(100_000);
    let o = ClientOptions {
        blksize: Some(1024),
        windowsize: Some(8),
        tsize: true,
        ..opts()
    };

    client::upload(h.addr, "pxelinux.0", &payload, &o)
        .await
        .unwrap();
    client::upload(h.addr, "/backup/router.cfg", b"hostname r1\n", &opts())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(
        std::fs::read(h.root().join("pxelinux.0")).unwrap(),
        b"original"
    );
    assert_eq!(
        std::fs::read(h.root().join("uploads/pxelinux.0")).unwrap(),
        payload
    );
    assert_eq!(
        std::fs::read(h.root().join("uploads/backup/router.cfg")).unwrap(),
        b"hostname r1\n"
    );

    // Kein Überschreiben ohne allow_overwrite.
    match client::upload(h.addr, "pxelinux.0", b"neu", &opts()).await {
        Err(TransferError::Peer { code: 6, .. }) => {}
        other => panic!("{other:?}"),
    }
    match client::upload(h.addr, "../escape.bin", b"x", &opts()).await {
        Err(TransferError::Peer { code: 2, .. }) => {}
        other => panic!("{other:?}"),
    }
    // Keine liegengebliebenen Temporärdateien.
    let leftovers: Vec<_> = std::fs::read_dir(h.root().join("uploads"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
        .collect();
    assert!(leftovers.is_empty());
}

#[tokio::test]
async fn uploads_above_the_limit_are_rejected() {
    let h = start(true, ClientFilter::default(), |_| {}).await;
    let payload = pattern(UPLOAD_LIMIT as usize + 1);
    // Mit tsize: Ablehnung schon vor dem ersten Block.
    let announced = ClientOptions {
        tsize: true,
        ..opts()
    };
    match client::upload(h.addr, "big1.bin", &payload, &announced).await {
        Err(TransferError::Peer { code: 3, .. }) => {}
        other => panic!("{other:?}"),
    }
    // Ohne tsize: Abbruch, sobald die Grenze überschritten ist.
    match client::upload(h.addr, "big2.bin", &payload, &opts()).await {
        Err(TransferError::Peer { code: 3, .. }) => {}
        other => panic!("{other:?}"),
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let uploads = h.root().join("uploads");
    assert!(!uploads.join("big1.bin").exists());
    assert!(!uploads.join("big2.bin").exists());
    let leftovers = std::fs::read_dir(&uploads)
        .map(|d| d.filter_map(Result::ok).count())
        .unwrap_or(0);
    assert_eq!(leftovers, 0, "keine Reste im Upload-Verzeichnis");
}

/// UDP-Proxy zwischen Client und Server, der jedes `drop_every`-te Paket verwirft.
async fn lossy_proxy(server: SocketAddr, drop_every: usize) -> SocketAddr {
    use tokio::net::UdpSocket;
    let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let back = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let addr = front.local_addr().unwrap();
    let client: Arc<std::sync::Mutex<Option<SocketAddr>>> = Arc::default();
    let server_tid: Arc<std::sync::Mutex<SocketAddr>> = Arc::new(std::sync::Mutex::new(server));

    let (f, b, c, s) = (
        front.clone(),
        back.clone(),
        client.clone(),
        server_tid.clone(),
    );
    tokio::spawn(async move {
        let mut buf = vec![0u8; 70_000];
        let mut n_pkt = 0usize;
        while let Ok((n, from)) = f.recv_from(&mut buf).await {
            *c.lock().unwrap() = Some(from);
            n_pkt += 1;
            if n_pkt > 1 && n_pkt.is_multiple_of(drop_every) {
                continue;
            }
            let to = *s.lock().unwrap();
            let _ = b.send_to(&buf[..n], to).await;
        }
    });
    tokio::spawn(async move {
        let mut buf = vec![0u8; 70_000];
        let mut n_pkt = 0usize;
        while let Ok((n, from)) = back.recv_from(&mut buf).await {
            *server_tid.lock().unwrap() = from;
            n_pkt += 1;
            if n_pkt % drop_every == 3 {
                continue;
            }
            let to = *client.lock().unwrap();
            if let Some(to) = to {
                let _ = front.send_to(&buf[..n], to).await;
            }
        }
    });
    addr
}

#[tokio::test]
async fn windowed_transfers_survive_packet_loss() {
    let data = pattern(300_000);
    let d = data.clone();
    let h = start(true, ClientFilter::default(), move |root| {
        std::fs::write(root.join("lossy.bin"), d).unwrap()
    })
    .await;
    let proxy = lossy_proxy(h.addr, 7).await;
    let o = ClientOptions {
        blksize: Some(1024),
        windowsize: Some(8),
        retries: 10,
        timeout: Duration::from_millis(300),
        ..opts()
    };
    let dl = client::download(proxy, "lossy.bin", &o).await.unwrap();
    assert!(dl.data == data, "Download unter Paketverlust beschädigt");

    let proxy = lossy_proxy(h.addr, 7).await;
    client::upload(proxy, "lossy-up.bin", &data, &o)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        std::fs::read(h.root().join("uploads/lossy-up.bin")).unwrap() == data,
        "Upload unter Paketverlust beschädigt"
    );
}

#[tokio::test]
async fn client_filter_blocks_requests() {
    let filter = ClientFilter::new(vec!["10.99.0.0/16".parse().unwrap()]);
    let h = start(false, filter, |root| {
        std::fs::write(root.join("a"), b"a").unwrap()
    })
    .await;
    match client::download(h.addr, "a", &opts()).await {
        Err(TransferError::Peer { code: 2, .. }) => {}
        other => panic!("{other:?}"),
    }
}
