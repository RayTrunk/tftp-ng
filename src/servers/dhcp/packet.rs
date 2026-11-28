//! DHCP-Paketformat (RFC 2131/2132) sowie PXE-Erkennung (RFC 4578) und Bootfile-Auswahl.

use std::fmt;
use std::net::Ipv4Addr;

use crate::config::BootFiles;
use crate::net::MacAddr;

pub const MAGIC: [u8; 4] = [99, 130, 83, 99];
pub const BOOTREQUEST: u8 = 1;
pub const BOOTREPLY: u8 = 2;
pub const FLAG_BROADCAST: u16 = 0x8000;

pub mod opt {
    pub const PAD: u8 = 0;
    pub const SUBNET_MASK: u8 = 1;
    pub const ROUTER: u8 = 3;
    pub const DNS: u8 = 6;
    pub const HOSTNAME: u8 = 12;
    pub const VENDOR_SPECIFIC: u8 = 43;
    pub const REQUESTED_IP: u8 = 50;
    pub const LEASE_TIME: u8 = 51;
    pub const MESSAGE_TYPE: u8 = 53;
    pub const SERVER_ID: u8 = 54;
    pub const PARAM_REQUEST: u8 = 55;
    pub const RENEWAL_TIME: u8 = 58;
    pub const REBINDING_TIME: u8 = 59;
    pub const VENDOR_CLASS: u8 = 60;
    pub const CLIENT_ID: u8 = 61;
    pub const TFTP_SERVER: u8 = 66;
    pub const BOOTFILE: u8 = 67;
    pub const USER_CLASS: u8 = 77;
    pub const CLIENT_ARCH: u8 = 93;
    pub const CLIENT_NDI: u8 = 94;
    pub const CLIENT_GUID: u8 = 97;
    pub const IPXE_ENCAP: u8 = 175;
    pub const END: u8 = 255;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    Discover = 1,
    Offer = 2,
    Request = 3,
    Decline = 4,
    Ack = 5,
    Nak = 6,
    Release = 7,
    Inform = 8,
}

impl MessageType {
    pub fn from_code(c: u8) -> Option<Self> {
        Some(match c {
            1 => Self::Discover,
            2 => Self::Offer,
            3 => Self::Request,
            4 => Self::Decline,
            5 => Self::Ack,
            6 => Self::Nak,
            7 => Self::Release,
            8 => Self::Inform,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Discover => "DISCOVER",
            Self::Offer => "OFFER",
            Self::Request => "REQUEST",
            Self::Decline => "DECLINE",
            Self::Ack => "ACK",
            Self::Nak => "NAK",
            Self::Release => "RELEASE",
            Self::Inform => "INFORM",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DhcpPacket {
    pub op: u8,
    pub htype: u8,
    pub hlen: u8,
    pub hops: u8,
    pub xid: u32,
    pub secs: u16,
    pub flags: u16,
    pub ciaddr: Ipv4Addr,
    pub yiaddr: Ipv4Addr,
    pub siaddr: Ipv4Addr,
    pub giaddr: Ipv4Addr,
    pub chaddr: [u8; 16],
    pub sname: String,
    pub file: String,
    pub options: Vec<(u8, Vec<u8>)>,
}

fn ip_at(b: &[u8], at: usize) -> Ipv4Addr {
    Ipv4Addr::new(b[at], b[at + 1], b[at + 2], b[at + 3])
}

fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

impl DhcpPacket {
    pub fn parse(b: &[u8]) -> Result<Self, &'static str> {
        if b.len() < 240 {
            return Err(crate::tr!("Paket zu kurz", "packet too short"));
        }
        if b[236..240] != MAGIC {
            return Err(crate::tr!(
                "kein DHCP-Magic-Cookie (BOOTP?)",
                "no DHCP magic cookie (BOOTP?)"
            ));
        }
        let mut options: Vec<(u8, Vec<u8>)> = Vec::new();
        let mut i = 240;
        while i < b.len() {
            let code = b[i];
            match code {
                opt::PAD => i += 1,
                opt::END => break,
                _ => {
                    let len = *b
                        .get(i + 1)
                        .ok_or(crate::tr!("Option abgeschnitten", "option truncated"))?
                        as usize;
                    let data = b
                        .get(i + 2..i + 2 + len)
                        .ok_or(crate::tr!("Option abgeschnitten", "option truncated"))?;
                    // RFC 3396: mehrfach vorkommende Optionen werden aneinandergehängt.
                    match options.iter_mut().find(|(c, _)| *c == code) {
                        Some((_, v)) => v.extend_from_slice(data),
                        None => options.push((code, data.to_vec())),
                    }
                    i += 2 + len;
                }
            }
        }
        let mut chaddr = [0u8; 16];
        chaddr.copy_from_slice(&b[28..44]);
        Ok(Self {
            op: b[0],
            htype: b[1],
            hlen: b[2],
            hops: b[3],
            xid: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            secs: u16::from_be_bytes([b[8], b[9]]),
            flags: u16::from_be_bytes([b[10], b[11]]),
            ciaddr: ip_at(b, 12),
            yiaddr: ip_at(b, 16),
            siaddr: ip_at(b, 20),
            giaddr: ip_at(b, 24),
            chaddr,
            sname: cstr(&b[44..108]),
            file: cstr(&b[108..236]),
            options,
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut b = vec![0u8; 240];
        b[0] = self.op;
        b[1] = self.htype;
        b[2] = self.hlen;
        b[3] = self.hops;
        b[4..8].copy_from_slice(&self.xid.to_be_bytes());
        b[8..10].copy_from_slice(&self.secs.to_be_bytes());
        b[10..12].copy_from_slice(&self.flags.to_be_bytes());
        b[12..16].copy_from_slice(&self.ciaddr.octets());
        b[16..20].copy_from_slice(&self.yiaddr.octets());
        b[20..24].copy_from_slice(&self.siaddr.octets());
        b[24..28].copy_from_slice(&self.giaddr.octets());
        b[28..44].copy_from_slice(&self.chaddr);
        let sname = self.sname.as_bytes();
        b[44..44 + sname.len().min(63)].copy_from_slice(&sname[..sname.len().min(63)]);
        let file = self.file.as_bytes();
        b[108..108 + file.len().min(127)].copy_from_slice(&file[..file.len().min(127)]);
        b[236..240].copy_from_slice(&MAGIC);
        for (code, data) in &self.options {
            // Lange Optionen auf mehrere Instanzen verteilen (RFC 3396).
            let chunks: Vec<&[u8]> = if data.is_empty() {
                vec![&[][..]]
            } else {
                data.chunks(255).collect()
            };
            for chunk in chunks {
                b.push(*code);
                b.push(chunk.len() as u8);
                b.extend_from_slice(chunk);
            }
        }
        b.push(opt::END);
        // Manche PXE-ROMs verwerfen Antworten unter der BOOTP-Mindestgröße von 300 Byte.
        if b.len() < 300 {
            b.resize(300, 0);
        }
        b
    }

    pub fn get(&self, code: u8) -> Option<&[u8]> {
        self.options
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, v)| v.as_slice())
    }

    pub fn set(&mut self, code: u8, data: impl Into<Vec<u8>>) {
        let data = data.into();
        match self.options.iter_mut().find(|(c, _)| *c == code) {
            Some((_, v)) => *v = data,
            None => self.options.push((code, data)),
        }
    }

    pub fn message_type(&self) -> Option<MessageType> {
        self.get(opt::MESSAGE_TYPE)
            .and_then(|v| v.first())
            .and_then(|&c| MessageType::from_code(c))
    }

    pub fn mac(&self) -> MacAddr {
        let mut m = [0u8; 6];
        m.copy_from_slice(&self.chaddr[..6]);
        MacAddr(m)
    }

    fn ip_option(&self, code: u8) -> Option<Ipv4Addr> {
        self.get(code).filter(|v| v.len() == 4).map(|v| ip_at(v, 0))
    }

    pub fn requested_ip(&self) -> Option<Ipv4Addr> {
        self.ip_option(opt::REQUESTED_IP)
    }

    pub fn server_id(&self) -> Option<Ipv4Addr> {
        self.ip_option(opt::SERVER_ID)
    }

    fn string_option(&self, code: u8) -> Option<String> {
        self.get(code).map(|v| {
            String::from_utf8_lossy(v)
                .trim_end_matches('\0')
                .to_string()
        })
    }

    pub fn vendor_class(&self) -> Option<String> {
        self.string_option(opt::VENDOR_CLASS)
    }

    pub fn hostname(&self) -> Option<String> {
        self.string_option(opt::HOSTNAME)
    }

    /// Option 77 – iPXE sendet sie als Klartext, RFC 3004 als längenpräfixierte Liste.
    pub fn user_class(&self) -> Option<String> {
        self.string_option(opt::USER_CLASS)
    }

    pub fn arch(&self) -> Option<ClientArch> {
        self.get(opt::CLIENT_ARCH)
            .filter(|v| v.len() >= 2)
            .map(|v| ClientArch::from_code(u16::from_be_bytes([v[0], v[1]])))
    }

    /// PXE- oder UEFI-HTTP-Boot-Client (Option 60).
    pub fn is_netboot_client(&self) -> bool {
        self.vendor_class()
            .is_some_and(|v| v.starts_with("PXEClient") || v.starts_with("HTTPClient"))
    }

    pub fn is_http_client(&self) -> bool {
        self.vendor_class()
            .is_some_and(|v| v.starts_with("HTTPClient"))
    }

    pub fn is_ipxe(&self) -> bool {
        self.user_class().is_some_and(|u| u.contains("iPXE")) || self.get(opt::IPXE_ENCAP).is_some()
    }

    /// Antwortgerüst (BOOTREPLY) mit den Kennungen der Anfrage.
    pub fn reply(&self, msg: MessageType, server_id: Ipv4Addr) -> Self {
        let mut r = Self {
            op: BOOTREPLY,
            htype: self.htype,
            hlen: self.hlen,
            hops: 0,
            xid: self.xid,
            secs: 0,
            flags: self.flags,
            ciaddr: Ipv4Addr::UNSPECIFIED,
            yiaddr: Ipv4Addr::UNSPECIFIED,
            siaddr: Ipv4Addr::UNSPECIFIED,
            giaddr: self.giaddr,
            chaddr: self.chaddr,
            sname: String::new(),
            file: String::new(),
            options: Vec::new(),
        };
        r.set(opt::MESSAGE_TYPE, [msg as u8]);
        r.set(opt::SERVER_ID, server_id.octets());
        r
    }
}

/// Client-Architektur nach RFC 4578 / IANA "Processor Architecture Types".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientArch {
    Bios,
    UefiIa32,
    UefiX64,
    UefiArm64,
    UefiX64Http,
    UefiArm64Http,
    Other(u16),
}

impl ClientArch {
    pub fn from_code(c: u16) -> Self {
        match c {
            0x0000 => Self::Bios,
            0x0006 => Self::UefiIa32,
            0x0007 | 0x0009 => Self::UefiX64,
            0x000B => Self::UefiArm64,
            0x0010 => Self::UefiX64Http,
            0x0013 => Self::UefiArm64Http,
            other => Self::Other(other),
        }
    }

    pub fn is_http(self) -> bool {
        matches!(self, Self::UefiX64Http | Self::UefiArm64Http)
    }
}

impl fmt::Display for ClientArch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bios => f.write_str("Legacy BIOS"),
            Self::UefiIa32 => f.write_str("UEFI IA32"),
            Self::UefiX64 => f.write_str("UEFI x64"),
            Self::UefiArm64 => f.write_str("UEFI ARM64"),
            Self::UefiX64Http => f.write_str("UEFI x64 (HTTP)"),
            Self::UefiArm64Http => f.write_str("UEFI ARM64 (HTTP)"),
            Self::Other(c) => write!(f, "Arch 0x{c:04X}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootDecision {
    /// Bootfile-Name (TFTP) bzw. vollständige URL (HTTP-Boot).
    pub bootfile: String,
    pub http: bool,
    pub arch: Option<ClientArch>,
    pub ipxe: bool,
}

/// Wählt das Bootfile anhand von Option 93 (Architektur), 77/175 (iPXE) und 60 (HTTPClient).
///
/// `http_base` ist z. B. `http://10.0.0.1:8080` – nur gesetzt, wenn der HTTP-Server läuft.
pub fn choose_boot(pkt: &DhcpPacket, boot: &BootFiles, http_base: Option<&str>) -> BootDecision {
    let arch = pkt.arch();
    let ipxe = pkt.is_ipxe();
    let name = if ipxe {
        // iPXE-Chainload-Weiche: kein erneutes Ausliefern von ipxe.efi → keine Boot-Schleife.
        boot.ipxe_script.clone()
    } else {
        match arch {
            Some(ClientArch::Bios) => boot.bios.clone(),
            Some(ClientArch::UefiX64 | ClientArch::UefiX64Http) => boot.uefi_x64.clone(),
            Some(ClientArch::UefiArm64 | ClientArch::UefiArm64Http) => boot.uefi_arm64.clone(),
            _ => boot.fallback.clone(),
        }
    };
    let wants_http = !ipxe && (pkt.is_http_client() || arch.is_some_and(ClientArch::is_http));
    if name.starts_with("http://") || name.starts_with("https://") {
        return BootDecision {
            bootfile: name,
            http: true,
            arch,
            ipxe,
        };
    }
    match http_base {
        Some(base) if wants_http => BootDecision {
            bootfile: format!(
                "{}/{}",
                base.trim_end_matches('/'),
                name.trim_start_matches('/')
            ),
            http: true,
            arch,
            ipxe,
        },
        _ => BootDecision {
            bootfile: name,
            http: false,
            arch,
            ipxe,
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn discover(mac: [u8; 6], extra: &[(u8, &[u8])]) -> DhcpPacket {
        let mut chaddr = [0u8; 16];
        chaddr[..6].copy_from_slice(&mac);
        let mut p = DhcpPacket {
            op: BOOTREQUEST,
            htype: 1,
            hlen: 6,
            hops: 0,
            xid: 0x1234_5678,
            secs: 0,
            flags: FLAG_BROADCAST,
            ciaddr: Ipv4Addr::UNSPECIFIED,
            yiaddr: Ipv4Addr::UNSPECIFIED,
            siaddr: Ipv4Addr::UNSPECIFIED,
            giaddr: Ipv4Addr::UNSPECIFIED,
            chaddr,
            sname: String::new(),
            file: String::new(),
            options: vec![(opt::MESSAGE_TYPE, vec![MessageType::Discover as u8])],
        };
        for (c, v) in extra {
            p.set(*c, v.to_vec());
        }
        p
    }

    #[test]
    fn encode_parse_round_trip_and_long_options() {
        let mut p = discover(
            [1, 2, 3, 4, 5, 6],
            &[(opt::VENDOR_CLASS, b"PXEClient:Arch:00007:UNDI:003016")],
        );
        p.set(opt::HOSTNAME, vec![b'x'; 300]);
        p.file = "ipxe.efi".into();
        let raw = p.encode();
        assert!(raw.len() >= 300);
        let back = DhcpPacket::parse(&raw).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.mac().to_string(), "01:02:03:04:05:06");
        assert!(back.is_netboot_client());
    }

    #[test]
    fn rejects_short_and_bootp() {
        assert!(DhcpPacket::parse(&[0u8; 100]).is_err());
        assert!(DhcpPacket::parse(&[0u8; 300]).is_err());
    }

    fn boot() -> BootFiles {
        BootFiles::default()
    }

    #[test]
    fn arch_based_bootfile_selection() {
        let cases: [(&[u8], &str); 5] = [
            (&[0, 0], "undionly.kpxe"),
            (&[0, 7], "ipxe.efi"),
            (&[0, 9], "ipxe.efi"),
            (&[0, 0x0B], "bootaa64.efi"),
            (&[0x12, 0x34], "undionly.kpxe"),
        ];
        for (arch, expected) in cases {
            let p = discover([0; 6], &[(opt::CLIENT_ARCH, arch)]);
            assert_eq!(
                choose_boot(&p, &boot(), None).bootfile,
                expected,
                "arch {arch:?}"
            );
        }
        let p = discover([0; 6], &[]);
        assert_eq!(choose_boot(&p, &boot(), None).bootfile, "undionly.kpxe");
    }

    #[test]
    fn ipxe_gets_script_to_break_boot_loop() {
        let p = discover(
            [0; 6],
            &[(opt::CLIENT_ARCH, &[0, 7]), (opt::USER_CLASS, b"iPXE")],
        );
        let d = choose_boot(&p, &boot(), Some("http://10.0.0.1:8080"));
        assert!(d.ipxe);
        assert_eq!(d.bootfile, "boot.ipxe");
        assert!(!d.http);
    }

    #[test]
    fn uefi_http_boot_gets_url() {
        let p = discover(
            [0; 6],
            &[
                (opt::CLIENT_ARCH, &[0, 0x10]),
                (opt::VENDOR_CLASS, b"HTTPClient:Arch:00016"),
            ],
        );
        let d = choose_boot(&p, &boot(), Some("http://10.0.0.1:8080"));
        assert!(d.http);
        assert_eq!(d.bootfile, "http://10.0.0.1:8080/ipxe.efi");
        // Ohne laufenden HTTP-Server: Dateiname bleibt (Fallback auf TFTP).
        assert_eq!(choose_boot(&p, &boot(), None).bootfile, "ipxe.efi");
    }
}
