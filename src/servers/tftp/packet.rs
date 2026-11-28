//! TFTP-Paketformat (RFC 1350) inkl. OACK (RFC 2347).

use std::fmt;

pub const OP_RRQ: u16 = 1;
pub const OP_WRQ: u16 = 2;
pub const OP_DATA: u16 = 3;
pub const OP_ACK: u16 = 4;
pub const OP_ERROR: u16 = 5;
pub const OP_OACK: u16 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Octet,
    NetAscii,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub filename: String,
    pub mode: Mode,
    /// Optionen in Kleinbuchstaben, Reihenfolge wie vom Client gesendet.
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet<'a> {
    Rrq(Request),
    Wrq(Request),
    Data { block: u16, data: &'a [u8] },
    Ack(u16),
    Error { code: u16, message: String },
    Oack(Vec<(String, String)>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum ErrorCode {
    Undefined = 0,
    FileNotFound = 1,
    AccessViolation = 2,
    DiskFull = 3,
    IllegalOperation = 4,
    UnknownTid = 5,
    FileExists = 6,
    NoSuchUser = 7,
    OptionNegotiation = 8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub &'static str);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ParseError {}

fn u16_at(buf: &[u8], at: usize) -> Result<u16, ParseError> {
    buf.get(at..at + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .ok_or(ParseError(crate::tr!("Paket zu kurz", "packet too short")))
}

/// Zerlegt NUL-terminierte Strings.
fn cstrings(buf: &[u8]) -> Result<Vec<String>, ParseError> {
    if buf.is_empty() {
        return Ok(Vec::new());
    }
    if *buf.last().unwrap() != 0 {
        return Err(ParseError(crate::tr!(
            "String nicht NUL-terminiert",
            "string not NUL-terminated"
        )));
    }
    Ok(buf[..buf.len() - 1]
        .split(|&b| b == 0)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect())
}

fn parse_request(body: &[u8]) -> Result<Request, ParseError> {
    let strings = cstrings(body)?;
    let mut it = strings.into_iter();
    let filename = it
        .next()
        .filter(|f| !f.is_empty())
        .ok_or(ParseError(crate::tr!(
            "Dateiname fehlt",
            "file name missing"
        )))?;
    let mode = match it.next().map(|m| m.to_ascii_lowercase()).as_deref() {
        Some("octet") => Mode::Octet,
        Some("netascii") => Mode::NetAscii,
        Some("mail") => {
            return Err(ParseError(crate::tr!(
                "Modus 'mail' wird nicht unterstützt",
                "mode 'mail' is not supported"
            )));
        }
        _ => {
            return Err(ParseError(crate::tr!(
                "unbekannter Transfermodus",
                "unknown transfer mode"
            )));
        }
    };
    let rest: Vec<String> = it.collect();
    let options = rest
        .chunks(2)
        .filter(|c| c.len() == 2 && !c[0].is_empty())
        .map(|c| (c[0].to_ascii_lowercase(), c[1].clone()))
        .collect();
    Ok(Request {
        filename,
        mode,
        options,
    })
}

impl<'a> Packet<'a> {
    pub fn parse(buf: &'a [u8]) -> Result<Self, ParseError> {
        let op = u16_at(buf, 0)?;
        let body = &buf[2..];
        match op {
            OP_RRQ => Ok(Packet::Rrq(parse_request(body)?)),
            OP_WRQ => Ok(Packet::Wrq(parse_request(body)?)),
            OP_DATA => Ok(Packet::Data {
                block: u16_at(buf, 2)?,
                data: &buf[4..],
            }),
            OP_ACK => Ok(Packet::Ack(u16_at(buf, 2)?)),
            OP_ERROR => {
                let code = u16_at(buf, 2)?;
                let message = cstrings(&buf[4..])
                    .ok()
                    .and_then(|v| v.into_iter().next())
                    .unwrap_or_default();
                Ok(Packet::Error { code, message })
            }
            OP_OACK => {
                let strings = cstrings(body)?;
                Ok(Packet::Oack(
                    strings
                        .chunks(2)
                        .filter(|c| c.len() == 2)
                        .map(|c| (c[0].to_ascii_lowercase(), c[1].clone()))
                        .collect(),
                ))
            }
            _ => Err(ParseError(crate::tr!(
                "unbekannter Opcode",
                "unknown opcode"
            ))),
        }
    }
}

pub fn encode_data(out: &mut Vec<u8>, block: u16, data: &[u8]) {
    out.clear();
    out.extend_from_slice(&OP_DATA.to_be_bytes());
    out.extend_from_slice(&block.to_be_bytes());
    out.extend_from_slice(data);
}

pub fn encode_ack(block: u16) -> [u8; 4] {
    let mut b = [0u8; 4];
    b[0..2].copy_from_slice(&OP_ACK.to_be_bytes());
    b[2..4].copy_from_slice(&block.to_be_bytes());
    b
}

pub fn encode_error(code: ErrorCode, message: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + message.len());
    out.extend_from_slice(&OP_ERROR.to_be_bytes());
    out.extend_from_slice(&(code as u16).to_be_bytes());
    out.extend_from_slice(message.as_bytes());
    out.push(0);
    out
}

pub fn encode_oack(options: &[(String, String)]) -> Vec<u8> {
    let mut out = OP_OACK.to_be_bytes().to_vec();
    push_options(&mut out, options);
    out
}

pub fn encode_request(
    write: bool,
    filename: &str,
    mode: Mode,
    options: &[(String, String)],
) -> Vec<u8> {
    let op = if write { OP_WRQ } else { OP_RRQ };
    let mut out = op.to_be_bytes().to_vec();
    out.extend_from_slice(filename.as_bytes());
    out.push(0);
    out.extend_from_slice(if mode == Mode::Octet {
        b"octet"
    } else {
        b"netascii"
    });
    out.push(0);
    push_options(&mut out, options);
    out
}

fn push_options(out: &mut Vec<u8>, options: &[(String, String)]) {
    for (k, v) in options {
        out.extend_from_slice(k.as_bytes());
        out.push(0);
        out.extend_from_slice(v.as_bytes());
        out.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trip() {
        let opts = vec![
            ("blksize".to_string(), "1468".to_string()),
            ("tsize".to_string(), "0".to_string()),
        ];
        let raw = encode_request(false, "pxelinux.0", Mode::Octet, &opts);
        match Packet::parse(&raw).unwrap() {
            Packet::Rrq(r) => {
                assert_eq!(r.filename, "pxelinux.0");
                assert_eq!(r.mode, Mode::Octet);
                assert_eq!(r.options, opts);
            }
            p => panic!("{p:?}"),
        }
    }

    #[test]
    fn option_names_are_case_insensitive_and_mode_too() {
        let raw = b"\x00\x02fw.bin\x00OCTET\x00BlkSize\x001024\x00";
        let Packet::Wrq(r) = Packet::parse(raw).unwrap() else {
            panic!()
        };
        assert_eq!(r.options, vec![("blksize".to_string(), "1024".to_string())]);
    }

    #[test]
    fn data_ack_error_oack() {
        let mut buf = Vec::new();
        encode_data(&mut buf, 7, b"abc");
        assert_eq!(
            Packet::parse(&buf).unwrap(),
            Packet::Data {
                block: 7,
                data: b"abc"
            }
        );
        assert_eq!(
            Packet::parse(&encode_ack(65535)).unwrap(),
            Packet::Ack(65535)
        );
        assert_eq!(
            Packet::parse(&encode_error(ErrorCode::FileNotFound, "nope")).unwrap(),
            Packet::Error {
                code: 1,
                message: "nope".into()
            }
        );
        let oack = encode_oack(&[("windowsize".into(), "16".into())]);
        assert_eq!(
            Packet::parse(&oack).unwrap(),
            Packet::Oack(vec![("windowsize".into(), "16".into())])
        );
    }

    #[test]
    fn malformed_packets() {
        assert!(Packet::parse(b"\x00").is_err());
        assert!(Packet::parse(b"\x00\x09").is_err());
        assert!(Packet::parse(b"\x00\x01file\x00octet").is_err());
        assert!(Packet::parse(b"\x00\x01\x00octet\x00").is_err());
        assert!(Packet::parse(b"\x00\x01f\x00mail\x00").is_err());
    }
}
