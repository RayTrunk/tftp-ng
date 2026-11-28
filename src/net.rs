//! Erkennung lokaler IPv4-Interfaces für Dropdown (GUI) und `--interface`-Validierung.

use std::fmt;
use std::net::Ipv4Addr;

use anyhow::{Context, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetInterface {
    pub name: String,
    pub addr: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub prefix_len: u8,
    pub broadcast: Option<Ipv4Addr>,
    pub is_loopback: bool,
}

impl NetInterface {
    /// Netzadresse (z. B. `192.168.1.0`).
    pub fn network(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.addr) & u32::from(self.netmask))
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        let mask = u32::from(self.netmask);
        u32::from(ip) & mask == u32::from(self.addr) & mask
    }
}

impl fmt::Display for NetInterface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} – {}/{} ({})",
            self.addr,
            self.network(),
            self.prefix_len,
            self.name
        )
    }
}

/// Ethernet-MAC-Adresse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct MacAddr(pub [u8; 6]);

impl MacAddr {
    /// Ohne Trennzeichen, Kleinbuchstaben (`001122aabbcc`).
    pub fn to_raw_lower(self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Ohne Trennzeichen, Großbuchstaben (`001122AABBCC`).
    pub fn to_raw_upper(self) -> String {
        self.0.iter().map(|b| format!("{b:02X}")).collect()
    }
}

impl fmt::Display for MacAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = self.0;
        write!(
            f,
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5]
        )
    }
}

impl std::str::FromStr for MacAddr {
    type Err = String;

    /// Akzeptiert `aa:bb:cc:dd:ee:ff`, `aa-bb-…` und `aabbccddeeff`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex: String = s
            .chars()
            .filter(|c| !matches!(c, ':' | '-' | '.'))
            .collect();
        if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("ungültige MAC-Adresse: {s}"));
        }
        let mut out = [0u8; 6];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|e| e.to_string())?;
        }
        Ok(MacAddr(out))
    }
}

/// Erstes Nicht-Loopback-Interface – Fallback, wenn an `0.0.0.0` gebunden wird,
/// aber eine konkrete Server-Adresse (z. B. für DHCP Option 54/66) gebraucht wird.
pub fn primary_ipv4() -> Option<NetInterface> {
    list_ipv4_interfaces()
        .ok()?
        .into_iter()
        .find(|i| !i.is_loopback)
}

/// Alle IPv4-Interfaces: Nicht-Loopback zuerst, danach nach Adresse sortiert.
pub fn list_ipv4_interfaces() -> Result<Vec<NetInterface>> {
    let mut list: Vec<NetInterface> = if_addrs::get_if_addrs()
        .context("Netzwerk-Interfaces konnten nicht ermittelt werden")?
        .into_iter()
        .filter_map(|iface| match iface.addr {
            if_addrs::IfAddr::V4(v4) => Some(NetInterface {
                is_loopback: v4.ip.is_loopback(),
                name: iface.name,
                addr: v4.ip,
                netmask: v4.netmask,
                prefix_len: u32::from(v4.netmask).leading_ones() as u8,
                broadcast: v4.broadcast,
            }),
            if_addrs::IfAddr::V6(_) => None,
        })
        .collect();
    list.sort_by(|a, b| a.is_loopback.cmp(&b.is_loopback).then(a.addr.cmp(&b.addr)));
    list.dedup_by(|a, b| a.addr == b.addr);
    Ok(list)
}

/// Sucht das Interface mit genau dieser Adresse.
pub fn find_interface(addr: Ipv4Addr) -> Result<Option<NetInterface>> {
    Ok(list_ipv4_interfaces()?.into_iter().find(|i| i.addr == addr))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(addr: [u8; 4], mask: [u8; 4]) -> NetInterface {
        let netmask = Ipv4Addr::from(mask);
        NetInterface {
            name: "eth0".into(),
            addr: Ipv4Addr::from(addr),
            netmask,
            prefix_len: u32::from(netmask).leading_ones() as u8,
            broadcast: None,
            is_loopback: false,
        }
    }

    #[test]
    fn network_and_contains() {
        let i = iface([192, 168, 10, 42], [255, 255, 255, 0]);
        assert_eq!(i.network(), Ipv4Addr::new(192, 168, 10, 0));
        assert_eq!(i.prefix_len, 24);
        assert!(i.contains(Ipv4Addr::new(192, 168, 10, 200)));
        assert!(!i.contains(Ipv4Addr::new(192, 168, 11, 1)));
        assert_eq!(i.to_string(), "192.168.10.42 – 192.168.10.0/24 (eth0)");
    }

    #[test]
    fn mac_parse_and_format() {
        let m: MacAddr = "00-11-22-AA-bb-cc".parse().unwrap();
        assert_eq!(m.to_string(), "00:11:22:aa:bb:cc");
        assert_eq!(m.to_raw_upper(), "001122AABBCC");
        assert_eq!("001122aabbcc".parse::<MacAddr>().unwrap(), m);
        assert!("00:11:22".parse::<MacAddr>().is_err());
    }

    #[test]
    fn loopback_is_sorted_last() {
        let list = list_ipv4_interfaces().unwrap();
        if let Some(pos) = list.iter().position(|i| i.is_loopback) {
            assert!(list[pos..].iter().all(|i| i.is_loopback));
        }
    }
}
