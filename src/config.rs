//! Laden, Erzeugen und Validieren der portablen `tftp-ng.toml` inkl. benannter Profile.
//!
//! Die Datei liegt standardmäßig neben der Executable. Relative Pfade in einem Profil
//! werden relativ zum Verzeichnis der Konfigurationsdatei aufgelöst, damit der gesamte
//! Ordner (Binary + Config + Root) auf einen USB-Stick kopiert werden kann.

use std::collections::BTreeMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use ipnet::IpNet;
use serde::{Deserialize, Serialize};

pub const CONFIG_FILE_NAME: &str = "tftp-ng.toml";
pub const DEFAULT_PROFILE: &str = "default";

/// Größte nach RFC 2348 zulässige Blockgröße.
pub const MAX_BLKSIZE: u16 = 65464;
/// Kleinste nach RFC 2348 zulässige Blockgröße.
pub const MIN_BLKSIZE: u16 = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Sprache der Oberfläche und Meldungen (`auto`, `de`, `en`).
    pub language: crate::i18n::Language,
    /// Profil, das ohne `--profile` geladen wird.
    pub active_profile: String,
    /// Darstellung der GUI (im Headless-Betrieb ohne Wirkung).
    pub ui: UiConfig,
    /// Stand der mitgelieferten Profile, den diese Datei schon kennt. Fehlt der Eintrag
    /// (ältere Datei), gilt 1; neuere Standardprofile werden dann einmalig nachgetragen.
    #[serde(default = "first_profile_set")]
    pub profile_set: u32,
    pub profiles: BTreeMap<String, Profile>,
}

/// Aktueller Stand der mitgelieferten Profile.
pub const PROFILE_SET: u32 = 2;

/// Mit welchem Stand ein Standardprofil dazukam. Stand 1: `default`, `pxe-install`,
/// `voip-provisioning`, `router-recovery`.
const ADDED_PROFILES: [(u32, &str); 1] = [(2, "syslog-collector")];

fn first_profile_set() -> u32 {
    1
}

/// Farbdesign der GUI. Die Farben der Quill-Designs stammen aus dem Editor Quillpad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeId {
    /// Das ursprüngliche dunkle tftp-NG-Design (Logo-Farben).
    #[default]
    TftpNg,
    Light,
    Dark,
    SolarizedLight,
    SolarizedDark,
    Nord,
    Monokai,
    Sepia,
    HighContrast,
    Win98,
}

impl ThemeId {
    pub const ALL: [Self; 10] = [
        Self::TftpNg,
        Self::Light,
        Self::Dark,
        Self::SolarizedLight,
        Self::SolarizedDark,
        Self::Nord,
        Self::Monokai,
        Self::Sepia,
        Self::HighContrast,
        Self::Win98,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::TftpNg => "tftp-NG",
            Self::Light => crate::tr!("Hell", "Light"),
            Self::Dark => crate::tr!("Dunkel", "Dark"),
            Self::SolarizedLight => crate::tr!("Solarized hell", "Solarized light"),
            Self::SolarizedDark => crate::tr!("Solarized dunkel", "Solarized dark"),
            Self::Nord => "Nord",
            Self::Monokai => "Monokai",
            Self::Sepia => "Sepia",
            Self::HighContrast => crate::tr!("Hoher Kontrast", "High contrast"),
            Self::Win98 => "Windows 98",
        }
    }
}

/// Einstellungen der Oberfläche.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    pub theme: ThemeId,
    /// Zoomfaktor der GUI (0.75 bis 2.0).
    pub zoom: f32,
    /// Installierte Schriftfamilie für die Oberfläche; `None` = eingebaute Schrift.
    pub font: Option<String>,
    /// Installierte Schriftfamilie für Daten (Pfade, IPs, Logs); `None` = eingebaute Schrift.
    pub mono_font: Option<String>,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: ThemeId::default(),
            zoom: 1.0,
            font: None,
            mono_font: None,
        }
    }
}

/// Erlaubter Bereich für [`UiConfig::zoom`].
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.75..=2.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub description: String,
    /// IPv4-Adresse, an die alle Dienste gebunden werden (`0.0.0.0` = alle Interfaces).
    pub interface: Ipv4Addr,
    /// Root-Verzeichnis für TFTP (und HTTP, sofern dort nichts anderes gesetzt ist).
    pub root_dir: PathBuf,
    /// Write-Jail: Uploads landen ausschließlich hier (relativ zu `root_dir`).
    pub upload_dir: PathBuf,
    /// Bereits vorhandene Dateien im Upload-Verzeichnis überschreiben dürfen.
    pub allow_overwrite: bool,
    /// Höchstgröße eines Uploads (TFTP und HTTP) in MiB; `0` = unbegrenzt.
    pub max_upload_mb: u64,
    /// Auto-Shutdown nach N Minuten; `0` = deaktiviert.
    pub auto_shutdown_minutes: u32,
    /// Optionale Logdatei (zusätzlich zu GUI und stdout).
    pub log_file: Option<PathBuf>,
    pub tftp: TftpConfig,
    pub http: HttpConfig,
    pub templates: TemplateConfig,
    pub iso_mounts: Vec<PathBuf>,
    pub syslog: SyslogConfig,
    pub dhcp: DhcpConfig,
    pub security: SecurityConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TftpConfig {
    pub enabled: bool,
    pub port: u16,
    /// WRQ erlauben. Standard: aus (Read-Only).
    pub allow_write: bool,
    /// Obergrenze für ausgehandelte `blksize` (RFC 2348).
    pub max_blksize: u16,
    /// Obergrenze für ausgehandelte `windowsize` (RFC 7440).
    pub max_windowsize: u16,
    /// Standard-Retransmit-Timeout in Sekunden, wenn der Client keins aushandelt.
    pub timeout_secs: u8,
    pub retries: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HttpConfig {
    pub enabled: bool,
    pub port: u16,
    /// Eigenes Root-Verzeichnis; nicht gesetzt = `root_dir` des Profils.
    pub root_dir: Option<PathBuf>,
    /// PUT/POST-Uploads in das Upload-Verzeichnis erlauben.
    pub allow_upload: bool,
    /// Fehlt das iPXE-Skript (`dhcp.boot.ipxe_script`), ein Bootmenü für die eingebundenen
    /// Live-ISOs erzeugen.
    pub boot_menu: bool,
    /// SMB-Freigabe mit dem entpackten Inhalt einer Windows-ISO (`\\server\freigabe`).
    /// Gesetzt: Windows-Einträge im Bootmenü verbinden sich damit und starten `setup.exe`
    /// von dort. Leer: nur Windows PE bzw. Setup ohne Installationsquelle.
    pub windows_share: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct TemplateConfig {
    pub enabled: bool,
    pub rules: Vec<TemplateRule>,
}

/// Fehlt eine angefragte Datei, deren Name auf `pattern` passt, wird `template` gerendert.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateRule {
    /// Glob-ähnliches Muster, z. B. `sep*.cnf.xml` oder `*.cfg`.
    pub pattern: String,
    /// Template-Datei relativ zum Root-Verzeichnis.
    pub template: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SyslogConfig {
    pub enabled: bool,
    pub port: u16,
    /// Optional: eingehende Meldungen zusätzlich in diese Datei schreiben.
    pub save_file: Option<PathBuf>,
    /// Ab dieser Größe (MiB) wird die Datei nach `<datei>.1` rotiert; 0 = nie rotieren.
    pub rotate_mb: u64,
    /// Anzahl aufbewahrter alter Dateien (`.1` … `.N`); die älteste fällt bei Rotation weg.
    pub keep_files: u32,
}

/// Obergrenze für `syslog.keep_files`.
pub const MAX_SYSLOG_KEEP_FILES: u32 = 99;

impl SyslogConfig {
    /// Rotationsgrenze in Bytes; `None` = nie rotieren.
    pub fn rotate_bytes(&self) -> Option<u64> {
        (self.rotate_mb > 0).then(|| self.rotate_mb.saturating_mul(1024 * 1024))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DhcpMode {
    /// Vollwertiger DHCP-Server mit eigener Adressvergabe.
    Full,
    /// Nur PXE-Antworten, Adressvergabe bleibt beim bestehenden DHCP-Server.
    Proxy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DhcpConfig {
    pub enabled: bool,
    pub mode: DhcpMode,
    pub pool_start: Ipv4Addr,
    pub pool_size: u16,
    pub subnet_mask: Ipv4Addr,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub lease_secs: u32,
    /// Option 66 / siaddr; nicht gesetzt = Adresse des gebundenen Interfaces.
    pub next_server: Option<Ipv4Addr>,
    pub boot: BootFiles,
    /// Nur Modus "full": vor dem Start nach fremden DHCP-Servern suchen und bei einem Fund
    /// für die Sitzung auf ProxyDHCP ausweichen, damit nie zwei Server Adressen vergeben.
    pub rogue_guard: bool,
}

/// Bootfiles je nach Client-Architektur (Option 93, RFC 4578) bzw. iPXE (Option 77).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BootFiles {
    /// 0x0000 – Legacy BIOS.
    pub bios: String,
    /// 0x0007 / 0x0009 – UEFI x64.
    pub uefi_x64: String,
    /// 0x000B – UEFI ARM64.
    pub uefi_arm64: String,
    /// Wird ausgeliefert, wenn die User-Class (Option 77) `iPXE` meldet.
    pub ipxe_script: String,
    /// Wenn Option 93 fehlt oder unbekannt ist.
    pub fallback: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct SecurityConfig {
    /// Erlaubte Clients als IP oder CIDR. Leer = keine Einschränkung.
    pub allowed_clients: Vec<IpNet>,
}

// ---------------------------------------------------------------------------
// Defaults
// ---------------------------------------------------------------------------

/// Beschreibungen der mitgelieferten Profile, Deutsch und Englisch. In der Datei steht die
/// Fassung der Sprache beim ersten Start; angezeigt wird immer die aktuelle Sprache.
const BUILTIN_DESCRIPTIONS: [(&str, &str); 5] = [
    (
        "Standardprofil: TFTP read-only auf allen Interfaces",
        "Default profile: read-only TFTP on all interfaces",
    ),
    (
        "PXE/UEFI-Netzwerkinstallation via ProxyDHCP + TFTP + HTTP",
        "PXE/UEFI network installation via ProxyDHCP + TFTP + HTTP",
    ),
    (
        "Telefon-Provisionierung mit gerätespezifischen Templates",
        "Phone provisioning with device-specific templates",
    ),
    (
        "Firmware-Recovery/Backup: TFTP mit Upload-Jail und Syslog",
        "Firmware recovery/backup: TFTP with upload jail and Syslog",
    ),
    (
        "Syslog-Sammler: empfängt Meldungen auf UDP 514 und schreibt sie nach syslog.log",
        "Syslog collector: receives messages on UDP 514 and writes them to syslog.log",
    ),
];

fn builtin_description(i: usize) -> &'static str {
    let (de, en) = BUILTIN_DESCRIPTIONS[i];
    match crate::i18n::current() {
        crate::i18n::Lang::De => de,
        crate::i18n::Lang::En => en,
    }
}

impl Profile {
    /// Beschreibung für die Anzeige: Unveränderte Texte der mitgelieferten Profile erscheinen
    /// in der aktuellen Sprache, eigene Texte so, wie sie in der Datei stehen.
    pub fn display_description(&self) -> &str {
        let d = self.description.as_str();
        match BUILTIN_DESCRIPTIONS
            .iter()
            .position(|(de, en)| d == *de || d == *en)
        {
            Some(i) => builtin_description(i),
            None => d,
        }
    }
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            description: builtin_description(0).into(),
            interface: Ipv4Addr::UNSPECIFIED,
            root_dir: PathBuf::from("tftp-root"),
            upload_dir: PathBuf::from("uploads"),
            allow_overwrite: false,
            max_upload_mb: 1024,
            auto_shutdown_minutes: 0,
            log_file: None,
            tftp: TftpConfig::default(),
            http: HttpConfig::default(),
            templates: TemplateConfig::default(),
            iso_mounts: Vec::new(),
            syslog: SyslogConfig::default(),
            dhcp: DhcpConfig::default(),
            security: SecurityConfig::default(),
        }
    }
}

impl Default for TftpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: 69,
            allow_write: false,
            max_blksize: MAX_BLKSIZE,
            max_windowsize: 64,
            timeout_secs: 3,
            retries: 5,
        }
    }
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 8080,
            root_dir: None,
            allow_upload: false,
            boot_menu: true,
            windows_share: String::new(),
        }
    }
}

impl Default for SyslogConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 514,
            save_file: None,
            rotate_mb: 64,
            keep_files: 5,
        }
    }
}

impl Default for DhcpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: DhcpMode::Proxy,
            pool_start: Ipv4Addr::new(192, 168, 1, 100),
            pool_size: 50,
            subnet_mask: Ipv4Addr::new(255, 255, 255, 0),
            gateway: None,
            dns: Vec::new(),
            lease_secs: 3600,
            next_server: None,
            boot: BootFiles::default(),
            rogue_guard: true,
        }
    }
}

impl Default for BootFiles {
    fn default() -> Self {
        Self {
            bios: "undionly.kpxe".into(),
            uefi_x64: "ipxe.efi".into(),
            uefi_arm64: "bootaa64.efi".into(),
            ipxe_script: "boot.ipxe".into(),
            fallback: "undionly.kpxe".into(),
        }
    }
}

impl Default for Config {
    /// Erststart-Konfiguration mit typischen Presets.
    fn default() -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert(DEFAULT_PROFILE.to_string(), Profile::default());

        profiles.insert(
            "pxe-install".to_string(),
            Profile {
                description: builtin_description(1).into(),
                auto_shutdown_minutes: 60,
                http: HttpConfig {
                    enabled: true,
                    ..HttpConfig::default()
                },
                dhcp: DhcpConfig {
                    enabled: true,
                    mode: DhcpMode::Proxy,
                    ..DhcpConfig::default()
                },
                ..Profile::default()
            },
        );

        profiles.insert(
            "voip-provisioning".to_string(),
            Profile {
                description: builtin_description(2).into(),
                http: HttpConfig {
                    enabled: true,
                    ..HttpConfig::default()
                },
                templates: TemplateConfig {
                    enabled: true,
                    rules: vec![
                        TemplateRule {
                            pattern: "sep*.cnf.xml".into(),
                            template: PathBuf::from("templates/sep-default.cnf.xml"),
                        },
                        TemplateRule {
                            pattern: "*.cfg".into(),
                            template: PathBuf::from("templates/default.cfg"),
                        },
                    ],
                },
                syslog: SyslogConfig {
                    enabled: true,
                    port: 1514,
                    ..SyslogConfig::default()
                },
                ..Profile::default()
            },
        );

        profiles.insert(
            "router-recovery".to_string(),
            Profile {
                description: builtin_description(3).into(),
                auto_shutdown_minutes: 30,
                tftp: TftpConfig {
                    allow_write: true,
                    ..TftpConfig::default()
                },
                syslog: SyslogConfig {
                    enabled: true,
                    ..SyslogConfig::default()
                },
                ..Profile::default()
            },
        );

        profiles.insert(
            "syslog-collector".to_string(),
            Profile {
                description: builtin_description(4).into(),
                tftp: TftpConfig {
                    enabled: false,
                    ..TftpConfig::default()
                },
                syslog: SyslogConfig {
                    enabled: true,
                    save_file: Some(PathBuf::from("syslog.log")),
                    ..SyslogConfig::default()
                },
                ..Profile::default()
            },
        );

        Self {
            language: crate::i18n::Language::Auto,
            active_profile: DEFAULT_PROFILE.to_string(),
            ui: UiConfig::default(),
            profile_set: PROFILE_SET,
            profiles,
        }
    }
}

// ---------------------------------------------------------------------------
// Laden / Speichern
// ---------------------------------------------------------------------------

/// Legt der Windows-Installer neben die Executable. Dann steht die Konfiguration im
/// Benutzerprofil, weil normale Benutzer in `C:\Program Files` nicht schreiben dürfen.
pub const INSTALLED_MARKER: &str = "tftp-ng.installed";

/// Standardpfad: `tftp-ng.toml` neben der Executable (Portable-Betrieb). Bei einer
/// installierten Version (Markierungsdatei, aber keine `tftp-ng.toml` daneben) liegt sie unter
/// `%APPDATA%\tftp-NG` bzw. `~/.config/tftp-ng`.
pub fn default_config_path() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    config_path_in(&exe_dir, user_config_dir())
}

fn config_path_in(exe_dir: &Path, user_dir: Option<PathBuf>) -> PathBuf {
    let portable = exe_dir.join(CONFIG_FILE_NAME);
    if portable.is_file() || !exe_dir.join(INSTALLED_MARKER).is_file() {
        return portable;
    }
    user_dir.map_or(portable, |dir| dir.join(CONFIG_FILE_NAME))
}

/// Konfigurationsordner im Benutzerprofil.
fn user_config_dir() -> Option<PathBuf> {
    let non_empty = |key: &str| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        non_empty("APPDATA").map(|d| d.join("tftp-NG"))
    } else {
        non_empty("XDG_CONFIG_HOME")
            .or_else(|| non_empty("HOME").map(|h| h.join(".config")))
            .map(|d| d.join("tftp-ng"))
    }
}

/// Konfiguration plus Information, woher sie stammt.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: Config,
    pub path: PathBuf,
    /// `true`, wenn die Datei beim Laden neu angelegt wurde.
    pub created: bool,
    /// Standardprofile, die beim Laden nachgetragen wurden.
    pub added_profiles: Vec<String>,
}

impl LoadedConfig {
    /// Verzeichnis, gegen das relative Profilpfade aufgelöst werden.
    pub fn base_dir(&self) -> &Path {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    }
}

impl Config {
    /// Lädt die Datei oder legt sie mit Defaults an, falls sie nicht existiert.
    pub fn load_or_create(path: &Path) -> Result<LoadedConfig> {
        if path.exists() {
            let mut config = Self::load(path)?;
            let before = config.profile_set;
            let added_profiles = config.add_new_builtin_profiles();
            if config.profile_set != before {
                // Nicht schreibbar (z. B. schreibgeschützter Stick): nur für diese Sitzung.
                if let Err(e) = config.save(path) {
                    tracing::warn!(target: "core", "{e:#}");
                }
            }
            return Ok(LoadedConfig {
                config,
                path: path.to_path_buf(),
                created: false,
                added_profiles,
            });
        }
        let config = Config::default();
        config.save(path)?;
        Ok(LoadedConfig {
            config,
            path: path.to_path_buf(),
            created: true,
            added_profiles: Vec::new(),
        })
    }

    /// Trägt Standardprofile nach, die nach dem Stand dieser Datei dazugekommen sind, und hebt
    /// den Stand an. Gibt es schon ein Profil dieses Namens, bleibt es unverändert. Ein später
    /// gelöschtes Standardprofil kommt nicht wieder, weil der Stand dann schon aktuell ist.
    pub fn add_new_builtin_profiles(&mut self) -> Vec<String> {
        if self.profile_set >= PROFILE_SET {
            return Vec::new();
        }
        let mut defaults = Config::default().profiles;
        let mut added = Vec::new();
        for (set, name) in ADDED_PROFILES {
            if set > self.profile_set
                && !self.profiles.contains_key(name)
                && let Some(p) = defaults.remove(name)
            {
                self.profiles.insert(name.to_string(), p);
                added.push(name.to_string());
            }
        }
        self.profile_set = PROFILE_SET;
        added
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).with_context(|| {
            crate::trf!(
                "Konfiguration {} nicht lesbar",
                "Cannot read configuration {}",
                path.display()
            )
        })?;
        let config: Config = toml::from_str(&text).with_context(|| {
            crate::trf!(
                "Konfiguration {} ist ungültig",
                "Configuration {} is invalid",
                path.display()
            )
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let body = toml::to_string_pretty(self).context(crate::tr!(
            "Konfiguration nicht serialisierbar",
            "Cannot serialize configuration"
        ))?;
        let text = crate::trf!(
            "# tftp-NG Konfiguration – wird beim ersten Start automatisch erzeugt.\n\
             # Relative Pfade beziehen sich auf das Verzeichnis dieser Datei.\n\n{body}",
            "# tftp-NG configuration – created automatically on first start.\n\
             # Relative paths refer to the directory of this file.\n\n{body}"
        );
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).with_context(|| {
                crate::trf!(
                    "Verzeichnis {} nicht anlegbar",
                    "Cannot create directory {}",
                    parent.display()
                )
            })?;
        }
        fs::write(path, text).with_context(|| {
            crate::trf!(
                "Konfiguration {} nicht schreibbar",
                "Cannot write configuration {}",
                path.display()
            )
        })
    }

    pub fn validate(&self) -> Result<()> {
        if !ZOOM_RANGE.contains(&self.ui.zoom) {
            bail!(
                "{}",
                crate::trf!(
                    "ui.zoom muss zwischen {} und {} liegen",
                    "ui.zoom must be between {} and {}",
                    ZOOM_RANGE.start(),
                    ZOOM_RANGE.end()
                )
            );
        }
        if self.profiles.is_empty() {
            bail!(
                "{}",
                crate::tr!(
                    "Konfiguration enthält kein Profil",
                    "Configuration contains no profile"
                )
            );
        }
        if !self.profiles.contains_key(&self.active_profile) {
            bail!(
                "{}",
                crate::trf!(
                    "active_profile '{}' existiert nicht",
                    "active_profile '{}' does not exist",
                    self.active_profile
                )
            );
        }
        for (name, profile) in &self.profiles {
            profile
                .validate()
                .with_context(|| crate::trf!("Profil '{name}'", "Profile '{name}'"))?;
        }
        Ok(())
    }

    /// Liefert das gewünschte Profil oder – ohne Angabe – das aktive.
    pub fn profile(&self, name: Option<&str>) -> Result<(&str, &Profile)> {
        let name = name.unwrap_or(&self.active_profile);
        match self.profiles.get_key_value(name) {
            Some((k, p)) => Ok((k.as_str(), p)),
            None => bail!(
                "{}",
                crate::trf!(
                    "Profil '{name}' nicht gefunden. Verfügbar: {}",
                    "Profile '{name}' not found. Available: {}",
                    self.profiles.keys().cloned().collect::<Vec<_>>().join(", ")
                )
            ),
        }
    }
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        if self.tftp.enabled && self.tftp.port == 0 {
            bail!(
                "{}",
                crate::tr!("tftp.port darf nicht 0 sein", "tftp.port must not be 0")
            );
        }
        if self.http.enabled && self.http.port == 0 {
            bail!(
                "{}",
                crate::tr!("http.port darf nicht 0 sein", "http.port must not be 0")
            );
        }
        let share = &self.http.windows_share;
        if !share.is_empty()
            && (!share.starts_with("\\\\")
                || share.contains(['"', '\r', '\n', '&', '|', '%', '^', '<', '>', '(', ')', '!']))
        {
            bail!(
                "{}",
                crate::trf!(
                    "http.windows_share muss die Form \\\\server\\freigabe haben (ist: {share})",
                    "http.windows_share must look like \\\\server\\share (is: {share})"
                )
            );
        }
        if self.syslog.enabled && self.syslog.port == 0 {
            bail!(
                "{}",
                crate::tr!("syslog.port darf nicht 0 sein", "syslog.port must not be 0")
            );
        }
        if self.syslog.keep_files > MAX_SYSLOG_KEEP_FILES {
            bail!(
                "{}",
                crate::trf!(
                    "syslog.keep_files darf höchstens {MAX_SYSLOG_KEEP_FILES} sein",
                    "syslog.keep_files must be at most {MAX_SYSLOG_KEEP_FILES}"
                )
            );
        }
        if !(MIN_BLKSIZE..=MAX_BLKSIZE).contains(&self.tftp.max_blksize) {
            bail!(
                "{}",
                crate::trf!(
                    "tftp.max_blksize muss zwischen {MIN_BLKSIZE} und {MAX_BLKSIZE} liegen",
                    "tftp.max_blksize must be between {MIN_BLKSIZE} and {MAX_BLKSIZE}"
                )
            );
        }
        if self.tftp.max_windowsize == 0 {
            bail!(
                "{}",
                crate::tr!(
                    "tftp.max_windowsize muss mindestens 1 sein",
                    "tftp.max_windowsize must be at least 1"
                )
            );
        }
        if self.tftp.timeout_secs == 0 {
            bail!(
                "{}",
                crate::tr!(
                    "tftp.timeout_secs muss mindestens 1 sein",
                    "tftp.timeout_secs must be at least 1"
                )
            );
        }
        if self.root_dir.as_os_str().is_empty() {
            bail!(
                "{}",
                crate::tr!(
                    "root_dir darf nicht leer sein",
                    "root_dir must not be empty"
                )
            );
        }
        check_jail_path(&self.upload_dir).context("upload_dir")?;
        self.dhcp.validate().context("dhcp")?;
        Ok(())
    }

    /// Absolutes Root-Verzeichnis (relativ zur Konfigurationsdatei aufgelöst).
    pub fn resolved_root(&self, base: &Path) -> PathBuf {
        resolve(base, &self.root_dir)
    }

    /// Absolutes Upload-Verzeichnis innerhalb des Roots.
    /// Upload-Grenze in Bytes (`u64::MAX` = unbegrenzt).
    pub fn max_upload_bytes(&self) -> u64 {
        match self.max_upload_mb {
            0 => u64::MAX,
            mb => mb.saturating_mul(1024 * 1024),
        }
    }

    pub fn resolved_upload_dir(&self, base: &Path) -> PathBuf {
        self.resolved_root(base).join(&self.upload_dir)
    }

    pub fn resolved_log_file(&self, base: &Path) -> Option<PathBuf> {
        self.log_file.as_deref().map(|p| resolve(base, p))
    }
}

impl DhcpConfig {
    fn validate(&self) -> Result<()> {
        if !self.enabled || self.mode == DhcpMode::Proxy {
            return Ok(());
        }
        if self.pool_size == 0 {
            bail!(
                "{}",
                crate::tr!(
                    "pool_size muss mindestens 1 sein",
                    "pool_size must be at least 1"
                )
            );
        }
        let mask = u32::from(self.subnet_mask);
        if mask.leading_ones() + mask.trailing_zeros() != 32 {
            bail!(
                "{}",
                crate::trf!(
                    "subnet_mask {} ist keine gültige Netzmaske",
                    "subnet_mask {} is not a valid netmask",
                    self.subnet_mask
                )
            );
        }
        let start = u32::from(self.pool_start);
        let end = start
            .checked_add(u32::from(self.pool_size) - 1)
            .context(crate::tr!(
                "IP-Pool läuft über 255.255.255.255 hinaus",
                "IP pool extends beyond 255.255.255.255"
            ))?;
        if start & mask != end & mask {
            bail!(
                "{}",
                crate::trf!(
                    "IP-Pool {}+{} überschreitet das Subnetz",
                    "IP pool {}+{} exceeds the subnet",
                    self.pool_start,
                    self.pool_size
                )
            );
        }
        Ok(())
    }
}

/// Das Upload-Verzeichnis muss ein relativer Unterordner ohne `..` sein,
/// sonst könnte das Write-Jail aus dem Root ausbrechen oder mit ihm zusammenfallen.
fn check_jail_path(path: &Path) -> Result<()> {
    let mut has_normal = false;
    for c in path.components() {
        match c {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            _ => bail!(
                "{}",
                crate::trf!(
                    "muss ein relativer Unterordner ohne '..' sein: '{}'",
                    "must be a relative subfolder without '..': '{}'",
                    path.display()
                )
            ),
        }
    }
    if !has_normal {
        bail!(
            "{}",
            crate::tr!(
                "muss einen echten Unterordner benennen (sonst landen Uploads im Root)",
                "must name a real subfolder (otherwise uploads land in the root)"
            )
        );
    }
    Ok(())
}

fn resolve(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_version_keeps_its_config_in_the_profile() {
        let exe = tempfile::tempdir().unwrap();
        let user = exe.path().join("profile");
        // Portabel: keine Markierung, Konfiguration neben der Executable.
        assert_eq!(
            config_path_in(exe.path(), Some(user.clone())),
            exe.path().join(CONFIG_FILE_NAME)
        );
        // Installiert: Markierung vorhanden, Konfiguration im Benutzerprofil.
        fs::write(exe.path().join(INSTALLED_MARKER), "").unwrap();
        assert_eq!(
            config_path_in(exe.path(), Some(user.clone())),
            user.join(CONFIG_FILE_NAME)
        );
        assert_eq!(
            config_path_in(exe.path(), None),
            exe.path().join(CONFIG_FILE_NAME)
        );
        // Eine vorhandene tftp-ng.toml neben der Executable hat immer Vorrang.
        fs::write(exe.path().join(CONFIG_FILE_NAME), "").unwrap();
        assert_eq!(
            config_path_in(exe.path(), Some(user)),
            exe.path().join(CONFIG_FILE_NAME)
        );
    }

    #[test]
    fn new_builtin_profiles_are_added_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tftp-ng.toml");
        // Datei im Stand 1: ohne profile_set und ohne syslog-collector.
        let mut old = Config::default();
        old.profiles.remove("syslog-collector");
        let text = toml::to_string_pretty(&old).unwrap().replace(
            "profile_set = 2
",
            "",
        );
        assert!(!text.contains("profile_set"));
        fs::write(&path, text).unwrap();

        let loaded = Config::load_or_create(&path).unwrap();
        assert_eq!(loaded.added_profiles, ["syslog-collector"]);
        assert!(loaded.config.profiles.contains_key("syslog-collector"));
        assert_eq!(Config::load(&path).unwrap().profile_set, PROFILE_SET);

        // Gelöscht und gespeichert: kommt beim nächsten Laden nicht wieder.
        let mut cfg = loaded.config;
        cfg.profiles.remove("syslog-collector");
        cfg.save(&path).unwrap();
        let again = Config::load_or_create(&path).unwrap();
        assert!(again.added_profiles.is_empty());
        assert!(!again.config.profiles.contains_key("syslog-collector"));
    }

    #[test]
    fn builtin_descriptions_follow_the_language() {
        // Tests laufen auf Deutsch: Die englische Fassung aus der Datei wird deutsch angezeigt.
        let mut p = Profile {
            description: BUILTIN_DESCRIPTIONS[4].1.into(),
            ..Profile::default()
        };
        assert_eq!(p.display_description(), BUILTIN_DESCRIPTIONS[4].0);
        p.description = "Mein Labor".into();
        assert_eq!(p.display_description(), "Mein Labor");
        let cfg = Config::default();
        assert_eq!(cfg.profiles.len(), 5);
        let sys = &cfg.profiles["syslog-collector"];
        assert!(sys.syslog.enabled && !sys.tftp.enabled && !sys.dhcp.enabled);
    }

    #[test]
    fn default_config_round_trips_through_toml() {
        let cfg = Config::default();
        cfg.validate().unwrap();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn load_or_create_writes_defaults_on_first_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);

        let first = Config::load_or_create(&path).unwrap();
        assert!(first.created);
        assert!(path.exists());

        let second = Config::load_or_create(&path).unwrap();
        assert!(!second.created);
        assert_eq!(first.config, second.config);
    }

    #[test]
    fn partial_profiles_are_filled_with_defaults() {
        let cfg: Config = toml::from_str(
            r#"
            active_profile = "lab"
            [profiles.lab]
            interface = "10.0.0.5"
            [profiles.lab.tftp]
            allow_write = true
            "#,
        )
        .unwrap();
        cfg.validate().unwrap();
        let (_, lab) = cfg.profile(None).unwrap();
        assert_eq!(lab.interface, Ipv4Addr::new(10, 0, 0, 5));
        assert!(lab.tftp.allow_write);
        assert_eq!(lab.tftp.port, 69);
        assert_eq!(lab.upload_dir, PathBuf::from("uploads"));
    }

    #[test]
    fn unknown_profile_is_rejected() {
        let mut cfg = Config::default();
        assert!(cfg.profile(Some("gibt-es-nicht")).is_err());
        cfg.active_profile = "gibt-es-nicht".into();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let res: Result<Config, _> = toml::from_str("[profiles.default]\ntypo_key = 1\n");
        assert!(res.is_err());
    }

    #[test]
    fn upload_dir_must_stay_inside_root() {
        for bad in ["", ".", "..", "../outside", "uploads/../..", "/abs"] {
            let p = Profile {
                upload_dir: PathBuf::from(bad),
                ..Profile::default()
            };
            assert!(
                p.validate().is_err(),
                "'{bad}' hätte abgelehnt werden müssen"
            );
        }
        let ok = Profile {
            upload_dir: PathBuf::from("in/box"),
            ..Profile::default()
        };
        ok.validate().unwrap();
    }

    #[test]
    fn windows_share_cannot_break_install_bat() {
        let with = |s: &str| {
            let mut p = Profile::default();
            p.http.windows_share = s.into();
            p.validate()
        };
        with("").unwrap();
        with(r"\\nas\win11").unwrap();
        with(r"\\10.0.0.5\Install-Media_2").unwrap();
        for bad in [
            r"nas\win11",
            r"\\nas\win11 & del *",
            r"\\nas\%PATH%",
            r"\\nas\a^b",
            r"\\nas\a>b",
            r"\\nas\a)b",
            "\\\\nas\\a\nb",
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn upload_limit_in_bytes() {
        let mut p = Profile::default();
        assert_eq!(p.max_upload_bytes(), 1024 * 1024 * 1024);
        p.max_upload_mb = 0;
        assert_eq!(p.max_upload_bytes(), u64::MAX);
    }

    #[test]
    fn blksize_bounds_are_enforced() {
        let mut p = Profile::default();
        p.tftp.max_blksize = 7;
        assert!(p.validate().is_err());
        p.tftp.max_blksize = 512;
        p.validate().unwrap();
    }

    #[test]
    fn dhcp_pool_must_fit_subnet() {
        let mut p = Profile::default();
        p.dhcp.enabled = true;
        p.dhcp.mode = DhcpMode::Full;
        p.dhcp.pool_start = Ipv4Addr::new(192, 168, 1, 200);
        p.dhcp.pool_size = 100;
        assert!(p.validate().is_err());

        p.dhcp.pool_size = 50;
        p.validate().unwrap();

        p.dhcp.subnet_mask = Ipv4Addr::new(255, 0, 255, 0);
        assert!(p.validate().is_err());

        // ProxyDHCP vergibt keine Adressen, also wird der Pool nicht geprüft.
        p.dhcp.mode = DhcpMode::Proxy;
        p.validate().unwrap();
    }

    #[test]
    fn relative_paths_resolve_against_config_dir() {
        let base = Path::new("portable");
        let p = Profile::default();
        assert_eq!(p.resolved_root(base), base.join("tftp-root"));
        assert_eq!(
            p.resolved_upload_dir(base),
            base.join("tftp-root").join("uploads")
        );
    }
}
