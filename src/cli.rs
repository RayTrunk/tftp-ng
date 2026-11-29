//! Kommandozeilen-Interface (`clap`). CLI-Werte überschreiben das gewählte Profil.

use std::net::Ipv4Addr;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{ArgAction, Command, CommandFactory, FromArgMatches, Parser};

use crate::config::{Config, Profile};
use crate::i18n::{self, Lang, Language};

#[derive(Debug, Clone, Parser)]
#[command(
    name = "tftp-ng",
    version,
    author,
    long_version = concat!(
        env!("CARGO_PKG_VERSION"),
        "\n© 2026 ",
        env!("CARGO_PKG_AUTHORS"),
        "\nMIT OR Apache-2.0 – ",
        env!("CARGO_PKG_REPOSITORY")
    ),
    about = "tftp-NG – portabler TFTP/HTTP/Syslog/DHCP-PXE-Server",
    long_about = "tftp-NG – portabler TFTP/HTTP/Syslog/DHCP-PXE-Server.\n\n\
                  Ohne Argumente startet die grafische Oberfläche. Mit --headless laufen \
                  die Dienste ohne GUI (z. B. als Systemdienst oder in Skripten)."
)]
pub struct Cli {
    /// Ohne GUI starten (Dienste laufen bis Ctrl+C oder Auto-Shutdown).
    #[arg(long)]
    pub headless: bool,

    /// Pfad zur Konfigurationsdatei [Standard: tftp-ng.toml neben der Executable,
    /// bei installierter Version im Benutzerprofil].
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

    /// Fehlende iPXE-Bootdateien und wimboot von ipxe.org/GitHub ins Root laden und beenden.
    /// Vorhandene Dateien bleiben unverändert.
    #[arg(long)]
    pub download_ipxe: bool,

    /// Sprache (auto = Systemsprache; überschreibt `language` aus der Konfiguration).
    #[arg(long, value_enum, value_name = "SPRACHE")]
    pub lang: Option<crate::i18n::Language>,

    /// Ausführlichere Logs (-v = debug, -vv = trace).
    #[arg(long, short = 'v', action = ArgAction::Count)]
    pub verbose: u8,
}

/// Was die CLI für diese Sitzung überschrieben hat. „Speichern“ in der GUI schreibt diese
/// Werte nicht in die Datei, solange der Nutzer das jeweilige Feld nicht selbst ändert.
#[derive(Debug, Clone)]
pub struct SessionOverrides {
    pub profile: String,
    /// Profil, wie es in der Datei steht.
    pub disk: Profile,
    /// Profil mit den CLI-Overrides.
    pub session: Profile,
    /// `active_profile` aus der Datei, wenn `-p` ein anderes Profil gewählt hat.
    pub disk_active: Option<String>,
}

impl SessionOverrides {
    /// Setzt Felder, die noch den CLI-Wert tragen, vor dem Speichern auf den Dateiwert zurück.
    pub fn strip(&self, config: &mut Config) {
        if let Some(p) = config.profiles.get_mut(&self.profile) {
            if p.interface == self.session.interface {
                p.interface = self.disk.interface;
            }
            if p.root_dir == self.session.root_dir {
                p.root_dir = self.disk.root_dir.clone();
            }
            if p.auto_shutdown_minutes == self.session.auto_shutdown_minutes {
                p.auto_shutdown_minutes = self.disk.auto_shutdown_minutes;
            }
        }
        if let Some(active) = &self.disk_active
            && config.active_profile == self.profile
        {
            config.active_profile = active.clone();
        }
    }
}

impl Cli {
    /// Wie `Cli::parse()`, aber mit Hilfetexten in der gewählten Sprache. Setzt die Sprache
    /// vorläufig aus `--lang` bzw. der Systemsprache; die Konfiguration kann sie später ändern.
    pub fn parse_localized() -> Self {
        let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
        i18n::set(lang_from_args(&args).unwrap_or_default());
        let matches = localize(Cli::command(), i18n::current()).get_matches_from(args);
        Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit())
    }

    /// `true`, wenn die CLI irgendetwas am Profil oder an der Profilwahl überschreibt.
    pub fn has_overrides(&self) -> bool {
        self.profile.is_some()
            || self.interface.is_some()
            || self.root.is_some()
            || self.auto_shutdown.is_some()
    }

    /// Überträgt CLI-Overrides in das Profil.
    ///
    /// Ein per CLI angegebenes `--root` wird relativ zum aktuellen Arbeitsverzeichnis
    /// verstanden (nicht relativ zur Konfigurationsdatei) und deshalb absolut gemacht.
    pub fn apply_overrides(&self, profile: &mut Profile) -> Result<()> {
        if let Some(ip) = self.interface {
            profile.interface = ip;
        }
        if let Some(root) = &self.root {
            profile.root_dir = std::path::absolute(root).with_context(|| {
                crate::trf!(
                    "Root-Verzeichnis {} ungültig",
                    "Invalid root directory {}",
                    root.display()
                )
            })?;
        }
        if let Some(minutes) = self.auto_shutdown {
            profile.auto_shutdown_minutes = minutes;
        }
        profile.validate()
    }
}

/// Sucht `--lang <x>` bzw. `--lang=<x>` vor dem eigentlichen Parsen.
fn lang_from_args(args: &[std::ffi::OsString]) -> Option<Language> {
    use clap::ValueEnum;
    let mut it = args.iter().filter_map(|a| a.to_str());
    while let Some(a) = it.next() {
        let value = match a.strip_prefix("--lang") {
            Some("") => it.next(),
            Some(rest) => rest.strip_prefix('='),
            None => continue,
        };
        return value.and_then(|v| Language::from_str(v, true).ok());
    }
    None
}

/// Hilfetexte stehen auf Deutsch in den Doc-Kommentaren; für Englisch werden sie ersetzt.
fn localize(cmd: Command, lang: Lang) -> Command {
    if lang == Lang::De {
        return cmd;
    }
    let help: [(&str, &str, Option<&str>); 12] = [
        (
            "headless",
            "Run without GUI (services run until Ctrl+C or auto-shutdown).",
            None,
        ),
        (
            "config",
            "Path to the configuration file [default: tftp-ng.toml next to the executable; for the installed version in the user profile].",
            Some("PATH"),
        ),
        (
            "profile",
            "Profile to load [default: active_profile from the configuration].",
            Some("NAME"),
        ),
        (
            "interface",
            "IPv4 address of the interface the services bind to (0.0.0.0 = all).",
            Some("IP"),
        ),
        (
            "root",
            "Root directory for TFTP/HTTP (overrides the profile).",
            Some("DIR"),
        ),
        (
            "auto_shutdown",
            "Auto-shutdown after N minutes (0 = off; overrides the profile).",
            Some("MINUTES"),
        ),
        (
            "probe",
            "Run the network self-test (rogue DHCP, port conflicts, TFTP loopback) and exit.",
            None,
        ),
        ("list_profiles", "List available profiles and exit.", None),
        (
            "list_interfaces",
            "List detected IPv4 interfaces and exit.",
            None,
        ),
        (
            "download_ipxe",
            "Download missing iPXE boot files and wimboot from ipxe.org/GitHub into the root and exit. Existing files are kept.",
            None,
        ),
        (
            "lang",
            "Language (auto = system language; overrides `language` from the configuration).",
            Some("LANG"),
        ),
        (
            "verbose",
            "More verbose logs (-v = debug, -vv = trace).",
            None,
        ),
    ];
    let mut cmd = cmd
        .about("tftp-NG – portable TFTP/HTTP/Syslog/DHCP PXE server")
        .long_about(
            "tftp-NG – portable TFTP/HTTP/Syslog/DHCP PXE server.\n\n\
             Without arguments the graphical interface starts. With --headless the services \
             run without GUI (e.g. as a system service or in scripts).",
        );
    for (id, text, value) in help {
        cmd = cmd.mut_arg(id, |a| {
            let a = a.help(text);
            match value {
                Some(v) => a.value_name(v),
                None => a,
            }
        });
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_help_replaces_every_argument() {
        let cmd = localize(Cli::command(), Lang::En);
        cmd.clone().debug_assert();
        let help = cmd.clone().render_long_help().to_string();
        assert!(
            help.contains("Run without GUI") && help.contains("<MINUTES>"),
            "{help}"
        );
        for arg in cmd
            .get_arguments()
            .filter(|a| !matches!(a.get_id().as_str(), "help" | "version"))
        {
            let text = arg.get_help().map(ToString::to_string).unwrap_or_default();
            assert!(
                !text.contains("ü") && !text.contains(" und ") && !text.contains("Profil "),
                "nicht übersetzt: {} = {text}",
                arg.get_id()
            );
        }
    }

    #[test]
    fn lang_flag_found_before_parsing() {
        let args = |v: &[&str]| v.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert_eq!(
            lang_from_args(&args(&["x", "--lang", "en"])),
            Some(Language::En)
        );
        assert_eq!(
            lang_from_args(&args(&["x", "--lang=DE", "-v"])),
            Some(Language::De)
        );
        assert_eq!(lang_from_args(&args(&["x", "--headless"])), None);
    }

    #[test]
    fn clap_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn save_keeps_disk_values_unless_user_changed_them() {
        let mut config = Config::default();
        let disk = config.profiles["default"].clone();
        let mut session = disk.clone();
        session.interface = Ipv4Addr::new(10, 1, 2, 3);
        session.root_dir = "D:/images".into();
        session.auto_shutdown_minutes = 15;
        let o = SessionOverrides {
            profile: "default".into(),
            disk: disk.clone(),
            session: session.clone(),
            disk_active: Some("pxe-install".into()),
        };
        config.active_profile = "default".into();
        let mut changed = session.clone();
        changed.auto_shutdown_minutes = 30; // vom Nutzer in der GUI geändert
        config.profiles.insert("default".into(), changed);

        o.strip(&mut config);
        let p = &config.profiles["default"];
        assert_eq!(p.interface, disk.interface);
        assert_eq!(p.root_dir, disk.root_dir);
        assert_eq!(p.auto_shutdown_minutes, 30);
        assert_eq!(config.active_profile, "pxe-install");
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
