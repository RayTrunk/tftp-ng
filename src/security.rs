//! Client-Filter / Subnetz-Lock: optionale IP- bzw. CIDR-Whitelist für alle Dienste.

use std::net::IpAddr;

use ipnet::IpNet;

#[derive(Debug, Clone, Default)]
pub struct ClientFilter {
    allowed: Vec<IpNet>,
}

impl ClientFilter {
    pub fn new(allowed: Vec<IpNet>) -> Self {
        Self { allowed }
    }

    /// Leere Liste bedeutet: keine Einschränkung.
    pub fn is_restricted(&self) -> bool {
        !self.allowed.is_empty()
    }

    pub fn is_allowed(&self, ip: IpAddr) -> bool {
        let ip = canonical_ip(ip);
        self.allowed.is_empty() || self.allowed.iter().any(|net| net.contains(&ip))
    }
}

/// IPv4-mapped IPv6 (`::ffff:a.b.c.d`) wie die IPv4-Adresse behandeln.
pub fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(nets: &[&str]) -> ClientFilter {
        ClientFilter::new(nets.iter().map(|n| n.parse().unwrap()).collect())
    }

    #[test]
    fn empty_filter_allows_everything() {
        let f = ClientFilter::default();
        assert!(!f.is_restricted());
        assert!(f.is_allowed("8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn cidr_and_single_host() {
        let f = filter(&["10.0.0.0/24", "192.168.1.5/32"]);
        assert!(f.is_restricted());
        assert!(f.is_allowed("10.0.0.77".parse().unwrap()));
        assert!(f.is_allowed("192.168.1.5".parse().unwrap()));
        assert!(!f.is_allowed("192.168.1.6".parse().unwrap()));
        assert!(!f.is_allowed("10.0.1.1".parse().unwrap()));
    }

    #[test]
    fn ipv4_mapped_ipv6_is_normalised() {
        let f = filter(&["10.0.0.0/8"]);
        assert!(f.is_allowed("::ffff:10.1.2.3".parse().unwrap()));
        assert!(!f.is_allowed("::ffff:11.1.2.3".parse().unwrap()));
    }
}
