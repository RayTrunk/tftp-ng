//! Blockübertragung auf einem verbundenen UDP-Socket – von Server (RRQ/WRQ) und
//! Client (Download/Upload) gemeinsam genutzt.
//!
//! Sender: schickt bis zu `windowsize` Blöcke am Stück und wartet dann auf ein ACK.
//! Bestätigt der Empfänger nur einen Teil des Fensters, geht es ab dem nächsten
//! unbestätigten Block weiter (RFC 7440). Bei `windowsize = 1` werden doppelte ACKs
//! ignoriert (Schutz vor dem "Sorcerer's Apprentice"-Syndrom, RFC 1350).

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UdpSocket;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::packet::{ErrorCode, Packet, encode_ack, encode_data, encode_error};

#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub blksize: u16,
    pub windowsize: u16,
    pub timeout: Duration,
    pub retries: u8,
    /// Empfang: Abbruch mit "Disk full", sobald mehr Bytes ankommen (`u64::MAX` = unbegrenzt).
    pub max_bytes: u64,
}

#[derive(Debug)]
pub enum TransferError {
    Timeout,
    /// Gegenstelle hat mit einem ERROR-Paket abgebrochen.
    Peer {
        code: u16,
        message: String,
    },
    Protocol(&'static str),
    Io(io::Error),
    Cancelled,
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => f.write_str(crate::tr!(
                "Zeitüberschreitung (keine Antwort der Gegenstelle)",
                "timeout (no reply from peer)"
            )),
            Self::Peer { code, message } => {
                write!(
                    f,
                    "{}",
                    crate::trf!(
                        "Gegenstelle meldet Fehler {code}: {message}",
                        "peer reported error {code}: {message}"
                    )
                )
            }
            Self::Protocol(m) => write!(
                f,
                "{}",
                crate::trf!("Protokollfehler: {m}", "protocol error: {m}")
            ),
            Self::Io(e) => write!(f, "{}", crate::trf!("E/A-Fehler: {e}", "I/O error: {e}")),
            Self::Cancelled => f.write_str(crate::tr!(
                "abgebrochen (Server wird beendet)",
                "cancelled (server shutting down)"
            )),
        }
    }
}

impl std::error::Error for TransferError {}

impl From<io::Error> for TransferError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl TransferError {
    /// Passendes ERROR-Paket für die Gegenstelle (`None`, wenn sie selbst abgebrochen hat).
    pub fn reply(&self) -> Option<Vec<u8>> {
        match self {
            Self::Peer { .. } => None,
            Self::Timeout => Some(encode_error(ErrorCode::Undefined, "Timeout")),
            Self::Protocol(m) => Some(encode_error(ErrorCode::IllegalOperation, m)),
            Self::Io(e) if e.kind() == io::ErrorKind::StorageFull => {
                Some(encode_error(ErrorCode::DiskFull, "Disk full"))
            }
            Self::Io(_) => Some(encode_error(ErrorCode::Undefined, "I/O error")),
            Self::Cancelled => Some(encode_error(ErrorCode::Undefined, "Server shutting down")),
        }
    }
}

/// Empfängt ein Paket bis `deadline`. `Ok(None)` = Timeout.
async fn recv_until(
    sock: &UdpSocket,
    buf: &mut [u8],
    deadline: Instant,
    token: &CancellationToken,
) -> Result<Option<usize>, TransferError> {
    loop {
        tokio::select! {
            _ = token.cancelled() => return Err(TransferError::Cancelled),
            r = tokio::time::timeout_at(deadline, sock.recv(buf)) => match r {
                Err(_) => return Ok(None),
                Ok(Ok(n)) => return Ok(Some(n)),
                // Windows meldet ICMP "Port unreachable" als ConnectionReset auf UDP-Sockets.
                Ok(Err(e)) if matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused) => {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Ok(Err(e)) => return Err(e.into()),
            }
        }
    }
}

async fn read_full<R: AsyncRead + Unpin + ?Sized>(
    reader: &mut R,
    buf: &mut [u8],
) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = reader.read(&mut buf[filled..]).await?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

const RECV_BUF: usize = 65536 + 4;

/// Sendet den gesamten Inhalt von `reader`. Ist `oack` gesetzt, wird zuerst die OACK
/// geschickt und auf ACK(0) gewartet. Liefert die Anzahl übertragener Bytes.
pub async fn send_stream<R: AsyncRead + Unpin + ?Sized>(
    sock: &UdpSocket,
    reader: &mut R,
    p: &Params,
    oack: Option<&[u8]>,
    progress: &(dyn Fn(u64) + Sync),
    token: &CancellationToken,
) -> Result<u64, TransferError> {
    let mut buf = vec![0u8; RECV_BUF];

    if let Some(oack) = oack {
        let mut tries = 0u8;
        'resend: loop {
            sock.send(oack).await?;
            let deadline = Instant::now() + p.timeout;
            loop {
                match recv_until(sock, &mut buf, deadline, token).await? {
                    None => {
                        tries += 1;
                        if tries > p.retries {
                            return Err(TransferError::Timeout);
                        }
                        continue 'resend;
                    }
                    Some(n) => match Packet::parse(&buf[..n]) {
                        Ok(Packet::Ack(0)) => break 'resend,
                        Ok(Packet::Error { code, message }) => {
                            return Err(TransferError::Peer { code, message });
                        }
                        _ => {}
                    },
                }
            }
        }
    }

    let bs = usize::from(p.blksize);
    let ws = usize::from(p.windowsize.max(1));
    let mut window: VecDeque<Vec<u8>> = VecDeque::with_capacity(ws);
    let mut base: u64 = 1;
    let mut eof = false;
    let mut total = 0u64;
    let mut tries = 0u8;
    let mut pkt = Vec::with_capacity(bs + 4);

    loop {
        while window.len() < ws && !eof {
            let mut chunk = vec![0u8; bs];
            let n = read_full(reader, &mut chunk).await?;
            chunk.truncate(n);
            eof = n < bs;
            window.push_back(chunk);
        }

        for (i, chunk) in window.iter().enumerate() {
            encode_data(&mut pkt, (base + i as u64) as u16, chunk);
            sock.send(&pkt).await?;
        }

        let deadline = Instant::now() + p.timeout;
        let acked = loop {
            let Some(n) = recv_until(sock, &mut buf, deadline, token).await? else {
                break None;
            };
            match Packet::parse(&buf[..n]) {
                Ok(Packet::Ack(block)) => {
                    if let Some(k) = (0..window.len()).find(|&k| (base + k as u64) as u16 == block)
                    {
                        break Some(k);
                    }
                    // ACK auf den Block vor dem Fenster: Empfänger hat den Fensteranfang
                    // verloren → sofort neu senden (nur im Fenstermodus, siehe Moduldoku).
                    if ws > 1 && block == (base - 1) as u16 {
                        break None;
                    }
                }
                Ok(Packet::Error { code, message }) => {
                    return Err(TransferError::Peer { code, message });
                }
                _ => {}
            }
        };

        match acked {
            Some(k) => {
                tries = 0;
                for _ in 0..=k {
                    if let Some(chunk) = window.pop_front() {
                        total += chunk.len() as u64;
                        progress(chunk.len() as u64);
                    }
                }
                base += k as u64 + 1;
                if eof && window.is_empty() {
                    return Ok(total);
                }
            }
            None => {
                tries += 1;
                if tries > p.retries {
                    return Err(TransferError::Timeout);
                }
            }
        }
    }
}

/// Wandelt in netascii (RFC 764): `LF` → `CR LF`, einzelnes `CR` → `CR NUL`.
pub fn to_netascii(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 16);
    for &b in data {
        match b {
            b'\n' => out.extend_from_slice(b"\r\n"),
            b'\r' => out.extend_from_slice(b"\r\0"),
            _ => out.push(b),
        }
    }
    out
}

/// Dekodiert netascii blockübergreifend (`CR LF` → `LF`, `CR NUL` → `CR`).
#[derive(Debug, Default)]
pub struct NetasciiDecoder {
    pending_cr: bool,
}

impl NetasciiDecoder {
    pub fn decode(&mut self, input: &[u8], out: &mut Vec<u8>) {
        for &b in input {
            if self.pending_cr {
                self.pending_cr = false;
                match b {
                    b'\n' => out.push(b'\n'),
                    0 => out.push(b'\r'),
                    b'\r' => {
                        out.push(b'\r');
                        self.pending_cr = true;
                    }
                    other => out.extend_from_slice(&[b'\r', other]),
                }
            } else if b == b'\r' {
                self.pending_cr = true;
            } else {
                out.push(b);
            }
        }
    }

    pub fn finish(&mut self, out: &mut Vec<u8>) {
        if std::mem::take(&mut self.pending_cr) {
            out.push(b'\r');
        }
    }
}

/// Ergebnis eines vollständigen Empfangs.
#[derive(Debug, Clone, Copy)]
pub struct Received {
    pub bytes: u64,
    /// Nummer des letzten Blocks – für [`dally`].
    pub last_block: u16,
}

/// Empfängt Blöcke und schreibt sie nach `writer`.
///
/// * `initial_reply`: wird zuerst gesendet und bei Timeout wiederholt (OACK oder ACK(0)).
/// * `first_data`: bereits empfangenes erstes DATA-Paket (Client ohne Optionen).
///
/// Danach sollte der Aufrufer [`dally`] ausführen, damit ein verlorenes letztes ACK
/// noch einmal gesendet werden kann.
#[allow(clippy::too_many_arguments)]
pub async fn receive_stream<W: AsyncWrite + Unpin + ?Sized>(
    sock: &UdpSocket,
    writer: &mut W,
    p: &Params,
    initial_reply: Option<Vec<u8>>,
    first_data: Option<Vec<u8>>,
    mut decoder: Option<&mut NetasciiDecoder>,
    progress: &(dyn Fn(u64) + Sync),
    token: &CancellationToken,
) -> Result<Received, TransferError> {
    let bs = usize::from(p.blksize);
    let ws = usize::from(p.windowsize.max(1));
    let mut buf = vec![0u8; RECV_BUF];
    let mut scratch = Vec::new();
    let mut last_reply = initial_reply;
    if let Some(r) = &last_reply {
        sock.send(r).await?;
    }
    let mut pending = first_data;
    let mut expected: u64 = 1;
    let mut in_window = 0usize;
    let mut tries = 0u8;
    let mut total = 0u64;
    let mut nacked = false;

    loop {
        let n = if let Some(first) = pending.take() {
            let n = first.len().min(buf.len());
            buf[..n].copy_from_slice(&first[..n]);
            n
        } else {
            match recv_until(sock, &mut buf, Instant::now() + p.timeout, token).await? {
                Some(n) => n,
                None => {
                    tries += 1;
                    if tries > p.retries {
                        return Err(TransferError::Timeout);
                    }
                    if let Some(r) = &last_reply {
                        sock.send(r).await?;
                    }
                    in_window = 0;
                    continue;
                }
            }
        };

        match Packet::parse(&buf[..n]) {
            Ok(Packet::Data { block, data }) => {
                if block == expected as u16 {
                    if data.len() > bs {
                        return Err(TransferError::Protocol(crate::tr!(
                            "DATA-Block größer als blksize",
                            "DATA block larger than blksize"
                        )));
                    }
                    if total + data.len() as u64 > p.max_bytes {
                        return Err(TransferError::Io(io::Error::new(
                            io::ErrorKind::StorageFull,
                            crate::tr!("Upload-Grenze überschritten", "upload limit exceeded"),
                        )));
                    }
                    match decoder.as_deref_mut() {
                        Some(dec) => {
                            scratch.clear();
                            dec.decode(data, &mut scratch);
                            writer.write_all(&scratch).await?;
                        }
                        None => writer.write_all(data).await?,
                    }
                    total += data.len() as u64;
                    progress(data.len() as u64);
                    expected += 1;
                    in_window += 1;
                    tries = 0;
                    nacked = false;

                    let last = data.len() < bs;
                    if last || in_window >= ws {
                        let ack = encode_ack(block);
                        sock.send(&ack).await?;
                        last_reply = Some(ack.to_vec());
                        in_window = 0;
                    }
                    if last {
                        if let Some(dec) = decoder.as_deref_mut() {
                            scratch.clear();
                            dec.finish(&mut scratch);
                            writer.write_all(&scratch).await?;
                        }
                        writer.flush().await?;
                        return Ok(Received {
                            bytes: total,
                            last_block: block,
                        });
                    }
                } else if !nacked {
                    // Lücke oder Duplikat: letzten lückenlos empfangenen Block bestätigen.
                    let ack = encode_ack((expected - 1) as u16);
                    sock.send(&ack).await?;
                    last_reply = Some(ack.to_vec());
                    in_window = 0;
                    nacked = true;
                }
            }
            Ok(Packet::Oack(_)) if expected == 1 => {
                // Unser ACK(0) ging verloren, der Server wiederholt die OACK.
                if let Some(r) = &last_reply {
                    sock.send(r).await?;
                }
            }
            Ok(Packet::Error { code, message }) => {
                return Err(TransferError::Peer { code, message });
            }
            _ => {}
        }
    }
}

/// Nach dem letzten ACK kurz warten: wiederholt der Sender den letzten Block
/// (weil unser ACK verloren ging), wird erneut bestätigt.
pub async fn dally(
    sock: &UdpSocket,
    last_block: u16,
    timeout: Duration,
    token: &CancellationToken,
) {
    let deadline = Instant::now() + timeout.min(Duration::from_secs(2));
    let mut buf = vec![0u8; RECV_BUF];
    while let Ok(Some(n)) = recv_until(sock, &mut buf, deadline, token).await {
        if let Ok(Packet::Data { block, .. }) = Packet::parse(&buf[..n])
            && block == last_block
        {
            let _ = sock.send(&encode_ack(block)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netascii_round_trip_across_blocks() {
        let original = b"line1\nline2\r\nbare\rend\r";
        let encoded = to_netascii(original);
        assert_eq!(&encoded[..7], b"line1\r\n");
        let mut dec = NetasciiDecoder::default();
        let mut out = Vec::new();
        // In beliebig kleinen Stücken dekodieren – CR an Blockgrenzen muss funktionieren.
        for chunk in encoded.chunks(3) {
            dec.decode(chunk, &mut out);
        }
        dec.finish(&mut out);
        assert_eq!(out, original);
    }
}
