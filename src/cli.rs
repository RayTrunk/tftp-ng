//! Kommandozeilen-Interface (`clap`). CLI-Werte überschreiben das gewählte Profil.

use std::net::Ipv4Addr;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{ArgAction, Parser};

use crate::config::Profile;

#[derive(Debug, Clone, Parser)]
#[command(
    name = "tftp-ng",
    version,
    about = "tftp-NG – portabler TFTP/HTTP/Syslog/DHCP-PXE-Server",
    long_about = "tftp-NG – portabler TFTP/HTTP/Syslog/DHCP-PXE-Server.\n\n\
                  Ohne Argumente startet die grafische Oberfläche. Mit --headless laufen \
                  die Dienste ohne GUI (z. B. als Systemdienst oder in Skripten)."
)]
pub struct Cli {
    /// Ohne GUI starten (Dienste laufen bis Ctrl+C oder Auto-Shutdown).
    #[arg(long)]
    pub headless: bool,

    /// Pfad zur Konfigurationsdatei [Standard: tftp-ng.toml neben der Executable].
    #[arg(long, short = 'c', value_name = "PFAD")]
    pub config: Option<PathBuf>,

    /// Zu ladendes Profil [Standard: active_profile aus der Konfiguration].
    #[arg(long, short = 'p', value_name = "NAME")]
    pub profile: Option<String>,

    /// IPv4-Adresse des Interfaces, an das die Dienste gebunden werden (0.0.0.0 = alle).
    #[arg(long, short = 'i', value_name = "IP")]
    pub interface: Option<Ipv4Addr>,

    /// Root-Verzeichnis für TFTP/HTTP (überschreibt das Profil).
    #[arg(long, short = 'r', value_name = "VERZEICHNIS")]
    pub root: Option<PathBuf>,

    /// Auto-Shutdown nach N Minuten (0 = aus; überschreibt das Profil).
    #[arg(long, value_name = "MINUTEN")]
    pub auto_shutdown: Option<u32>,

    /// Netzwerk-Selbsttest ausführen (Rogue-DHCP, Port-Konflikte, TFTP-Loopback) und beenden.
    #[arg(long)]
    pub probe: bool,

    /// Verfügbare Profile auflisten und beenden.
    #[arg(long)]
    pub list_profiles: bool,

    /// Erkannte IPv4-Interfaces auflisten und beenden.
    #[arg(long)]
    pub list_interfaces: bool,

    /// Ausführlichere Logs (-v = debug, -vv = trace).
    #[arg(long, short = 'v', action = ArgAction::Count)]
    pub verbose: u8,
}

impl Cli {
    /// Überträgt CLI-Overrides in das Profil.
    ///
    /// Ein per CLI angegebenes `--root` wird relativ zum aktuellen Arbeitsverzeichnis
    /// verstanden (nicht relativ zur Konfigurationsdatei) und deshalb absolut gemacht.
    pub fn apply_overrides(&self, profile: &mut Profile) -> Result<()> {
        if let Some(ip) = self.interface {
            profile.interface = ip;
        }
        if let Some(root) = &self.root {
            profile.root_dir = std::path::absolute(root)
                .with_context(|| format!("Root-Verzeichnis {} ungültig", root.display()))?;
        }
        if let Some(minutes) = self.auto_shutdown {
            profile.auto_shutdown_minutes = minutes;
        }
        profile.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn clap_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn overrides_are_applied() {
        let cli = Cli::parse_from([
            "tftp-ng",
            "--headless",
            "--profile",
            "pxe-install",
            "--interface",
            "10.1.2.3",
            "--root",
            "images",
            "--auto-shutdown",
            "15",
        ]);
        assert!(cli.headless);
        assert_eq!(cli.profile.as_deref(), Some("pxe-install"));

        let mut p = Profile::default();
        cli.apply_overrides(&mut p).unwrap();
        assert_eq!(p.interface, Ipv4Addr::new(10, 1, 2, 3));
        assert!(p.root_dir.is_absolute());
        assert!(p.root_dir.ends_with("images"));
        assert_eq!(p.auto_shutdown_minutes, 15);
    }

    #[test]
    fn invalid_interface_is_rejected_by_parser() {
        assert!(Cli::try_parse_from(["tftp-ng", "--interface", "eth0"]).is_err());
    }
}
