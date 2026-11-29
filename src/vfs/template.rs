//! Template-Engine für gerätespezifische Provisionierungsdateien.
//!
//! Platzhalter (Groß-/Kleinschreibung egal):
//! `{{CLIENT_IP}}`, `{{CLIENT_MAC}}` (`aa:bb:…`), `{{CLIENT_MAC_RAW}}` (`aabb…`),
//! `{{CLIENT_MAC_UPPER}}` (`AABB…`), `{{SERVER_IP}}`, `{{FILENAME}}`,
//! `{{TIMESTAMP}}` (RFC 3339, lokale Zeit), `{{DATE}}` (`YYYY-MM-DD`).
//! Unbekannte Platzhalter bleiben unverändert stehen.

use std::net::IpAddr;

use crate::net::MacAddr;

#[derive(Debug, Clone)]
pub struct Vars {
    pub client_ip: IpAddr,
    pub server_ip: IpAddr,
    pub mac: Option<MacAddr>,
    pub filename: String,
}

impl Vars {
    fn value(&self, key: &str) -> Option<String> {
        let mac = || self.mac.map(|m| m.to_string()).unwrap_or_default();
        Some(match key.trim().to_ascii_uppercase().as_str() {
            "CLIENT_IP" => self.client_ip.to_string(),
            "SERVER_IP" => self.server_ip.to_string(),
            "CLIENT_MAC" => mac(),
            "CLIENT_MAC_RAW" => self.mac.map(MacAddr::to_raw_lower).unwrap_or_default(),
            "CLIENT_MAC_UPPER" => self.mac.map(MacAddr::to_raw_upper).unwrap_or_default(),
            "FILENAME" => self.filename.clone(),
            "TIMESTAMP" => chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            "DATE" => chrono::Local::now().format("%Y-%m-%d").to_string(),
            _ => return None,
        })
    }
}

/// Mitgelieferte Beispiel-Templates, passend zu den Regeln des Profils `voip-provisioning`.
const SAMPLES: [(&str, &[u8]); 2] = [
    (
        "sep-default.cnf.xml",
        include_bytes!("../../assets/templates/sep-default.cnf.xml"),
    ),
    (
        "default.cfg",
        include_bytes!("../../assets/templates/default.cfg"),
    ),
];

/// Inhalt des Beispiel-Templates mit diesem Dateinamen.
pub fn sample(file_name: &str) -> Option<&'static [u8]> {
    SAMPLES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(file_name))
        .map(|(_, c)| *c)
}

/// Ersetzt Platzhalter byteweise – Templates dürfen jede ASCII-kompatible Kodierung haben.
pub fn render(template: &[u8], vars: &Vars) -> Vec<u8> {
    let mut out = Vec::with_capacity(template.len() + 64);
    let mut rest = template;
    while let Some(start) = find(rest, b"{{") {
        out.extend_from_slice(&rest[..start]);
        let after = &rest[start + 2..];
        match find(after, b"}}") {
            Some(end) => {
                let key = String::from_utf8_lossy(&after[..end]);
                match vars.value(&key) {
                    Some(v) => out.extend_from_slice(v.as_bytes()),
                    None => out.extend_from_slice(&rest[start..start + 2 + end + 2]),
                }
                rest = &after[end + 2..];
            }
            None => {
                out.extend_from_slice(&rest[start..]);
                rest = &[];
            }
        }
    }
    out.extend_from_slice(rest);
    out
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Glob-Vergleich mit `*` und `?`, ohne Beachtung der Groß-/Kleinschreibung.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Extrahiert eine MAC aus einem Dateinamen, z. B. `SEP001122AABBCC.cnf.xml`,
/// `001565abcdef.cfg` oder `pxelinux.cfg/01-00-11-22-aa-bb-cc`.
pub fn extract_mac(name: &str) -> Option<MacAddr> {
    let bytes = name.as_bytes();

    // 1) Getrennte Schreibweise: mindestens 6 Hex-Paare mit '-' oder ':' – die letzten 6 zählen.
    let mut groups: Vec<&str> = Vec::new();
    for token in name.split(|c: char| !(c.is_ascii_hexdigit() || c == '-' || c == ':')) {
        let parts: Vec<&str> = token.split(['-', ':']).collect();
        if parts.len() >= 6 && parts.iter().all(|p| p.len() == 2) {
            groups = parts[parts.len() - 6..].to_vec();
        }
    }
    if groups.len() == 6 {
        return groups.concat().parse().ok();
    }

    // 2) 12 zusammenhängende Hex-Ziffern (bei längeren Läufen die letzten 12).
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_hexdigit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            if i - start >= 12 {
                return name[i - 12..i].parse().ok();
            }
        } else {
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(mac: Option<MacAddr>) -> Vars {
        Vars {
            client_ip: "192.168.1.50".parse().unwrap(),
            server_ip: "192.168.1.1".parse().unwrap(),
            mac,
            filename: "x.cfg".into(),
        }
    }

    #[test]
    fn renders_placeholders() {
        let mac = Some(MacAddr([0, 0x11, 0x22, 0xaa, 0xbb, 0xcc]));
        let out = render(
            b"srv={{SERVER_IP}} ip={{ client_ip }} mac={{CLIENT_MAC}} up={{CLIENT_MAC_UPPER}} keep={{OTHER}} open={{",
            &vars(mac),
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "srv=192.168.1.1 ip=192.168.1.50 mac=00:11:22:aa:bb:cc up=001122AABBCC keep={{OTHER}} open={{"
        );
        let ts = String::from_utf8(render(b"{{TIMESTAMP}}", &vars(None))).unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(&ts).is_ok(), "{ts}");
    }

    #[test]
    fn glob() {
        assert!(glob_match("sep*.cnf.xml", "SEP001122AABBCC.cnf.xml"));
        assert!(glob_match("*.cfg", "001565abcdef.cfg"));
        assert!(glob_match("a?c*", "abcdef"));
        assert!(!glob_match("*.cfg", "boot.ipxe"));
        assert!(!glob_match("sep*.xml", "sep.cnf"));
        assert!(glob_match("*", ""));
    }

    #[test]
    fn mac_extraction() {
        let m = MacAddr([0, 0x11, 0x22, 0xaa, 0xbb, 0xcc]);
        assert_eq!(extract_mac("SEP001122AABBCC.cnf.xml"), Some(m));
        assert_eq!(extract_mac("001122aabbcc.cfg"), Some(m));
        assert_eq!(extract_mac("01-00-11-22-aa-bb-cc"), Some(m));
        assert_eq!(extract_mac("cfg00:11:22:aa:bb:cc.txt"), Some(m));
        assert_eq!(extract_mac("default.cfg"), None);
    }
}
