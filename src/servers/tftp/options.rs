//! Option-Negotiation: RFC 2347 (Rahmen), 2348 (`blksize`), 2349 (`timeout`, `tsize`),
//! 7440 (`windowsize`).

use std::time::Duration;

use crate::config::{MAX_BLKSIZE, MIN_BLKSIZE};

pub const DEFAULT_BLKSIZE: u16 = 512;

/// Längster Retransmit-Timeout, den ein Client aushandeln darf. RFC 2349 erlaubt bis 255 s;
/// damit hielte eine stumme Sitzung ihre Ressourcen aber fast eine halbe Stunde.
pub const MAX_CLIENT_TIMEOUT: u8 = 30;

/// Speicher, den das Sendefenster einer Sitzung höchstens belegen darf (`blksize × windowsize`).
pub const WINDOW_BUDGET: u32 = 1024 * 1024;

/// Server-seitige Obergrenzen.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_blksize: u16,
    pub max_windowsize: u16,
    pub default_timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiated {
    pub blksize: u16,
    pub windowsize: u16,
    pub timeout: Duration,
    /// RRQ: tatsächliche Dateigröße; WRQ: vom Client angekündigte Größe.
    pub tsize: Option<u64>,
    /// Inhalt der OACK-Antwort; leer = keine OACK senden.
    pub oack: Vec<(String, String)>,
}

/// Verhandelt die vom Client angefragten Optionen.
///
/// `file_size` ist bei RRQ die Größe des auszuliefernden Inhalts. Unbekannte oder
/// ungültige Optionen werden ignoriert (RFC 2347: nicht in die OACK aufnehmen).
pub fn negotiate(
    requested: &[(String, String)],
    limits: &Limits,
    file_size: Option<u64>,
) -> Negotiated {
    let mut n = Negotiated {
        blksize: DEFAULT_BLKSIZE,
        windowsize: 1,
        timeout: limits.default_timeout,
        tsize: None,
        oack: Vec::new(),
    };
    for (name, value) in requested {
        // Doppelt angefragte Optionen nur einmal behandeln (sonst doppelt in der OACK).
        if n.oack.iter().any(|(k, _)| k == name) {
            continue;
        }
        match name.as_str() {
            "blksize" => {
                if let Ok(v) = value.trim().parse::<u32>()
                    && v >= u32::from(MIN_BLKSIZE)
                {
                    let v = v
                        .min(u32::from(limits.max_blksize))
                        .min(u32::from(MAX_BLKSIZE)) as u16;
                    n.blksize = v;
                    n.oack.push((name.clone(), v.to_string()));
                }
            }
            "windowsize" => {
                if let Ok(v) = value.trim().parse::<u32>()
                    && v >= 1
                {
                    let v = v.min(u32::from(limits.max_windowsize)).min(65535) as u16;
                    n.windowsize = v;
                    n.oack.push((name.clone(), v.to_string()));
                }
            }
            "timeout" => {
                // RFC 2349: 1–255 Sekunden; der Server muss den Wert unverändert bestätigen.
                // Längere Werte werden nicht bestätigt, es gilt dann der eigene Standard.
                if let Ok(v) = value.trim().parse::<u8>()
                    && (1..=MAX_CLIENT_TIMEOUT).contains(&v)
                {
                    n.timeout = Duration::from_secs(u64::from(v));
                    n.oack.push((name.clone(), v.to_string()));
                }
            }
            "tsize" => {
                if let Ok(v) = value.trim().parse::<u64>() {
                    match file_size {
                        // RRQ: Client sendet 0, Server antwortet mit der echten Größe.
                        Some(size) => {
                            n.tsize = Some(size);
                            n.oack.push((name.clone(), size.to_string()));
                        }
                        // WRQ: angekündigte Größe bestätigen.
                        None => {
                            n.tsize = Some(v);
                            n.oack.push((name.clone(), v.to_string()));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // Fenster auf das Speicherbudget begrenzen (z. B. blksize 65464 → höchstens 16 Blöcke).
    let fit = (WINDOW_BUDGET / u32::from(n.blksize)).max(1);
    if u32::from(n.windowsize) > fit {
        n.windowsize = fit as u16;
        if let Some((_, v)) = n.oack.iter_mut().find(|(k, _)| k == "windowsize") {
            *v = n.windowsize.to_string();
        }
    }
    n
}

/// Client-Seite: übernimmt die Werte aus einer OACK.
pub fn apply_oack(oack: &[(String, String)], default_timeout: Duration) -> Negotiated {
    let mut n = Negotiated {
        blksize: DEFAULT_BLKSIZE,
        windowsize: 1,
        timeout: default_timeout,
        tsize: None,
        oack: oack.to_vec(),
    };
    for (k, v) in oack {
        match k.as_str() {
            "blksize" => n.blksize = v.parse().unwrap_or(DEFAULT_BLKSIZE),
            "windowsize" => n.windowsize = v.parse().unwrap_or(1),
            "timeout" => {
                n.timeout = v
                    .parse()
                    .map(Duration::from_secs)
                    .unwrap_or(default_timeout)
            }
            "tsize" => n.tsize = v.parse().ok(),
            _ => {}
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits {
            max_blksize: 1468,
            max_windowsize: 32,
            default_timeout: Duration::from_secs(3),
        }
    }

    fn opts(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn no_options_means_no_oack() {
        let n = negotiate(&[], &limits(), Some(100));
        assert_eq!(n.blksize, 512);
        assert_eq!(n.windowsize, 1);
        assert!(n.oack.is_empty());
    }

    #[test]
    fn values_are_clamped() {
        let n = negotiate(
            &opts(&[
                ("blksize", "65464"),
                ("windowsize", "1000"),
                ("timeout", "5"),
            ]),
            &limits(),
            Some(1),
        );
        assert_eq!(n.blksize, 1468);
        assert_eq!(n.windowsize, 32);
        assert_eq!(n.timeout, Duration::from_secs(5));
        assert_eq!(
            n.oack,
            opts(&[("blksize", "1468"), ("windowsize", "32"), ("timeout", "5")])
        );
    }

    #[test]
    fn invalid_values_are_ignored() {
        let n = negotiate(
            &opts(&[
                ("blksize", "7"),
                ("windowsize", "0"),
                ("timeout", "0"),
                ("timeout", "300"),
                ("foo", "1"),
            ]),
            &limits(),
            Some(1),
        );
        assert!(n.oack.is_empty());
        assert_eq!(n.blksize, 512);
    }

    #[test]
    fn limits_protect_server_resources() {
        let big = Limits {
            max_blksize: 65464,
            max_windowsize: 64,
            default_timeout: Duration::from_secs(3),
        };
        let n = negotiate(
            &opts(&[
                ("blksize", "65464"),
                ("windowsize", "64"),
                ("timeout", "255"),
                ("blksize", "512"),
            ]),
            &big,
            Some(1),
        );
        assert_eq!(n.blksize, 65464, "erste blksize gilt, Duplikat ignoriert");
        assert_eq!(n.windowsize, 16, "1 MiB / 65464 Bytes");
        assert!(u32::from(n.blksize) * u32::from(n.windowsize) <= WINDOW_BUDGET);
        assert_eq!(n.timeout, Duration::from_secs(3), "255 s nicht bestätigt");
        assert_eq!(n.oack, opts(&[("blksize", "65464"), ("windowsize", "16")]));
        // Übliche PXE-Werte bleiben unverändert.
        let n = negotiate(
            &opts(&[("blksize", "1468"), ("windowsize", "64"), ("timeout", "30")]),
            &big,
            Some(1),
        );
        assert_eq!((n.blksize, n.windowsize), (1468, 64));
        assert_eq!(n.timeout, Duration::from_secs(30));
    }

    #[test]
    fn tsize_read_and_write() {
        let r = negotiate(&opts(&[("tsize", "0")]), &limits(), Some(123_456));
        assert_eq!(r.tsize, Some(123_456));
        assert_eq!(r.oack, opts(&[("tsize", "123456")]));
        let w = negotiate(&opts(&[("tsize", "999")]), &limits(), None);
        assert_eq!(w.tsize, Some(999));
    }
}
