//! Schlanker TFTP-Client – für den Loopback-Selbsttest und die Integrationstests.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;

use super::options::{DEFAULT_BLKSIZE, apply_oack};
use super::packet::{Mode, Packet, encode_ack, encode_request};
use super::transfer::{Params, TransferError, dally, receive_stream, send_stream};

#[derive(Debug, Clone)]
pub struct ClientOptions {
    pub blksize: Option<u16>,
    pub windowsize: Option<u16>,
    pub timeout: Duration,
    pub retries: u8,
    pub tsize: bool,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            blksize: None,
            windowsize: None,
            timeout: Duration::from_secs(2),
            retries: 3,
            tsize: false,
        }
    }
}

impl ClientOptions {
    fn request_options(&self, tsize: Option<u64>) -> Vec<(String, String)> {
        let mut o = Vec::new();
        if let Some(b) = self.blksize {
            o.push(("blksize".into(), b.to_string()));
        }
        if let Some(w) = self.windowsize {
            o.push(("windowsize".into(), w.to_string()));
        }
        if let Some(t) = tsize {
            o.push(("tsize".into(), t.to_string()));
        }
        o
    }
}

/// Ergebnis eines Downloads.
#[derive(Debug, Clone)]
pub struct Download {
    pub data: Vec<u8>,
    /// Vom Server per OACK gemeldete Größe.
    pub tsize: Option<u64>,
    pub blksize: u16,
    pub windowsize: u16,
}

async fn local_socket(server: SocketAddr) -> std::io::Result<UdpSocket> {
    let bind: SocketAddr = if server.ip().is_loopback() {
        "127.0.0.1:0".parse().unwrap()
    } else {
        "0.0.0.0:0".parse().unwrap()
    };
    UdpSocket::bind(bind).await
}

/// Sendet die Anfrage und wartet auf die erste Antwort des Servers (von dessen neuem Port).
async fn request(
    sock: &UdpSocket,
    server: SocketAddr,
    req: &[u8],
    opts: &ClientOptions,
    buf: &mut [u8],
) -> Result<(usize, SocketAddr), TransferError> {
    for _ in 0..=opts.retries {
        sock.send_to(req, server).await?;
        match tokio::time::timeout(opts.timeout, sock.recv_from(buf)).await {
            Ok(Ok((n, from))) if from.ip() == server.ip() => return Ok((n, from)),
            Ok(Ok(_)) | Err(_) => continue,
            Ok(Err(e)) => return Err(e.into()),
        }
    }
    Err(TransferError::Timeout)
}

pub async fn download(
    server: SocketAddr,
    filename: &str,
    opts: &ClientOptions,
) -> Result<Download, TransferError> {
    let sock = local_socket(server).await?;
    let req = encode_request(
        false,
        filename,
        Mode::Octet,
        &opts.request_options(opts.tsize.then_some(0)),
    );
    let mut buf = vec![0u8; 65536 + 4];
    let (n, from) = request(&sock, server, &req, opts, &mut buf).await?;
    sock.connect(from).await?;
    let token = CancellationToken::new();

    let (neg, initial, first) = match Packet::parse(&buf[..n]) {
        Ok(Packet::Oack(o)) => (
            apply_oack(&o, opts.timeout),
            Some(encode_ack(0).to_vec()),
            None,
        ),
        Ok(Packet::Data { block: 1, .. }) => {
            (apply_oack(&[], opts.timeout), None, Some(buf[..n].to_vec()))
        }
        Ok(Packet::Error { code, message }) => return Err(TransferError::Peer { code, message }),
        _ => {
            return Err(TransferError::Protocol(crate::tr!(
                "unerwartete Antwort auf RRQ",
                "unexpected reply to RRQ"
            )));
        }
    };
    let params = Params {
        blksize: neg.blksize,
        windowsize: neg.windowsize,
        timeout: neg.timeout,
        retries: opts.retries,
        max_bytes: u64::MAX,
    };
    let mut data = Vec::new();
    let received = receive_stream(
        &sock,
        &mut data,
        &params,
        initial,
        first,
        None,
        &|_| {},
        &token,
    )
    .await?;
    // Letztes ACK ggf. wiederholen, ohne den Aufrufer warten zu lassen.
    tokio::spawn(async move { dally(&sock, received.last_block, params.timeout, &token).await });
    Ok(Download {
        data,
        tsize: neg.tsize,
        blksize: neg.blksize,
        windowsize: neg.windowsize,
    })
}

pub async fn upload(
    server: SocketAddr,
    filename: &str,
    data: &[u8],
    opts: &ClientOptions,
) -> Result<(), TransferError> {
    let sock = local_socket(server).await?;
    let req = encode_request(
        true,
        filename,
        Mode::Octet,
        &opts.request_options(opts.tsize.then_some(data.len() as u64)),
    );
    let mut buf = vec![0u8; 65536 + 4];
    let (n, from) = request(&sock, server, &req, opts, &mut buf).await?;
    sock.connect(from).await?;

    let neg = match Packet::parse(&buf[..n]) {
        Ok(Packet::Oack(o)) => apply_oack(&o, opts.timeout),
        Ok(Packet::Ack(0)) => apply_oack(&[], opts.timeout),
        Ok(Packet::Error { code, message }) => return Err(TransferError::Peer { code, message }),
        _ => {
            return Err(TransferError::Protocol(crate::tr!(
                "unerwartete Antwort auf WRQ",
                "unexpected reply to WRQ"
            )));
        }
    };
    let params = Params {
        blksize: if neg.blksize == 0 {
            DEFAULT_BLKSIZE
        } else {
            neg.blksize
        },
        windowsize: neg.windowsize,
        timeout: neg.timeout,
        retries: opts.retries,
        max_bytes: u64::MAX,
    };
    let mut reader = data;
    send_stream(
        &sock,
        &mut reader,
        &params,
        None,
        &|_| {},
        &CancellationToken::new(),
    )
    .await?;
    Ok(())
}
