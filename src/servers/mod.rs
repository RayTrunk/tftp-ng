//! Netzwerkdienste. Jeder Dienst bekommt ein eigenes Untermodul, wird unabhängig
//! gestartet/gestoppt und an das Interface des aktiven Profils gebunden.
//!
pub mod dhcp;
pub mod http;
pub mod syslog;
pub mod tftp;

pub use tftp::human_bytes;

use std::fmt;

/// Herkunft einer Log-Meldung bzw. Art eines Dienstes. Dient auch als Filter in der GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServiceKind {
    Core,
    Tftp,
    Http,
    Syslog,
    Dhcp,
    Diag,
}

impl ServiceKind {
    pub const ALL: [ServiceKind; 6] = [
        ServiceKind::Core,
        ServiceKind::Tftp,
        ServiceKind::Http,
        ServiceKind::Syslog,
        ServiceKind::Dhcp,
        ServiceKind::Diag,
    ];

    /// Ordnet ein `tracing`-Target zu: explizite Targets (`"tftp"`) oder
    /// Modulpfade (`tftp_ng::servers::tftp::session`).
    pub fn from_target(target: &str) -> Self {
        let segment = target
            .strip_prefix("tftp_ng::servers::")
            .or_else(|| target.strip_prefix("tftp_ng::"))
            .unwrap_or(target)
            .split("::")
            .next()
            .unwrap_or_default();
        match segment {
            "tftp" => Self::Tftp,
            "http" => Self::Http,
            "syslog" => Self::Syslog,
            "dhcp" | "pxe" => Self::Dhcp,
            "diag" | "probe" => Self::Diag,
            _ => Self::Core,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Core => "CORE",
            Self::Tftp => "TFTP",
            Self::Http => "HTTP",
            Self::Syslog => "SYSLOG",
            Self::Dhcp => "DHCP/PXE",
            Self::Diag => "DIAG",
        }
    }
}

impl fmt::Display for ServiceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_mapping() {
        assert_eq!(ServiceKind::from_target("tftp"), ServiceKind::Tftp);
        assert_eq!(
            ServiceKind::from_target("tftp_ng::servers::dhcp::proxy"),
            ServiceKind::Dhcp
        );
        assert_eq!(ServiceKind::from_target("tftp_ng::diag"), ServiceKind::Diag);
        assert_eq!(
            ServiceKind::from_target("tftp_ng::config"),
            ServiceKind::Core
        );
        assert_eq!(ServiceKind::from_target("hyper::proto"), ServiceKind::Core);
    }
}
