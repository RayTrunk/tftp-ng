//! Grafische Oberfläche (eframe/egui). Die Dienste laufen im tokio-Runtime des
//! [`Supervisor`]; die GUI liest Logs, Transfers, Clients und Syslog aus dem
//! gemeinsamen Zustand und steuert Start/Stopp sowie den Auto-Shutdown.

mod dashboard;
mod dhcp;
mod diag;
mod fonts;
mod help;
mod services;
mod settings;
mod syslog;
mod theme;
mod widgets;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use eframe::egui::{self, Align, Button, Layout, RichText, Ui, vec2};

use crate::cli::SessionOverrides;
use crate::config::{Config, Profile};
use crate::diag::Report;
use crate::logging::LogEntry;
use crate::net::{self, NetInterface};
use crate::servers::ServiceKind;
use crate::servers::syslog::SyslogMessage;
use crate::shutdown::format_remaining;
use crate::state::ServiceStatus;
use crate::supervisor::{RunConfig, Supervisor};
use widgets::hint;

const MAX_LOG_ROWS: usize = 20_000;
const SHUTDOWN_CHOICES: [u32; 6] = [0, 15, 30, 60, 120, 240];

pub struct GuiInit {
    /// Programmstart – für die Messung der Startzeit bis zum ersten Frame.
    pub started: Instant,
    pub config: Config,
    pub config_path: PathBuf,
    pub profile_name: String,
    /// CLI-Overrides dieser Sitzung; werden beim Speichern nicht in die Datei übernommen.
    pub overrides: Option<SessionOverrides>,
    pub supervisor: Arc<Supervisor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Dashboard,
    Services,
    Dhcp,
    Syslog,
    Diag,
    Settings,
    Help,
}

impl Tab {
    const ALL: [Tab; 7] = [
        Tab::Dashboard,
        Tab::Services,
        Tab::Dhcp,
        Tab::Syslog,
        Tab::Diag,
        Tab::Settings,
        Tab::Help,
    ];

    fn label(self) -> &'static str {
        match self {
            Tab::Dashboard => crate::tr!("Dashboard / Live-Log", "Dashboard / Live log"),
            Tab::Services => "TFTP & HTTP",
            Tab::Dhcp => "DHCP / PXE",
            Tab::Syslog => "Syslog",
            Tab::Diag => crate::tr!("Diagnose & Sicherheit", "Diagnostics & Security"),
            Tab::Settings => crate::tr!("Einstellungen", "Settings"),
            Tab::Help => crate::tr!("Hilfe", "Help"),
        }
    }
}

struct Status {
    text: String,
    error: bool,
    at: Instant,
}

pub struct GuiApp {
    started: Option<Instant>,
    sup: Arc<Supervisor>,
    config: Config,
    saved: Config,
    config_path: PathBuf,
    selected: String,
    running_profile: Option<(String, Profile)>,
    overrides: Option<SessionOverrides>,
    /// DHCP läuft als ProxyDHCP, weil der Schutz beim Start einen fremden Server fand.
    pub(crate) dhcp_fallback: bool,
    tab: Tab,
    interfaces: Vec<NetInterface>,
    emblem: Option<egui::TextureHandle>,
    status: Option<Status>,
    rename_buf: String,

    // Dashboard
    logs: Vec<LogEntry>,
    log_next: u64,
    log_hidden: HashSet<ServiceKind>,
    log_search: String,
    log_follow: bool,

    // Syslog
    syslog: Vec<SyslogMessage>,
    syslog_next: u64,
    syslog_show: [bool; 3],
    syslog_source: String,
    syslog_search: String,
    syslog_follow: bool,

    // Diagnose
    diag_rx: Option<tokio::sync::oneshot::Receiver<Report>>,
    diag_report: Option<Report>,
    diag_started: Option<Instant>,
    whitelist_buf: String,
    font_catalog: fonts::FontCatalog,
    whitelist_profile: String,

    // TFTP & HTTP
    new_iso: String,
    new_rule: (String, String),

    // Hilfe
    help_search: String,
    help_chapter: usize,

    // Download von iPXE/wimboot
    download_rx: Option<std::sync::mpsc::Receiver<DownloadResult>>,
}

type DownloadResult = Vec<(String, anyhow::Result<crate::fetch::Fetched>)>;

pub fn run(init: GuiInit) -> anyhow::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("tftp-NG")
        .with_app_id("tftp-ng")
        .with_inner_size([1200.0, 780.0])
        .with_min_inner_size([900.0, 560.0]);
    if let Some(icon) = theme::icon_data(64) {
        viewport = viewport.with_icon(icon);
    }
    tracing::debug!(target: "core", "{}", crate::trf!("Initialisierung abgeschlossen nach {} ms, erzeuge Fenster", "Initialization finished after {} ms, creating window", init.started.elapsed().as_millis()));
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "tftp-NG",
        options,
        Box::new(move |cc| Ok(Box::new(GuiApp::new(cc, init)))),
    )
    .map_err(|e| {
        anyhow!(
            "{}",
            crate::trf!(
                "GUI konnte nicht gestartet werden: {e}. Mit --headless starten?",
                "Could not start the GUI: {e}. Try --headless?"
            )
        )
    })
}

impl GuiApp {
    fn new(cc: &eframe::CreationContext<'_>, init: GuiInit) -> Self {
        tracing::debug!(target: "core", "{}", crate::trf!("Fenster/GL bereit nach {} ms", "Window/GL ready after {} ms", init.started.elapsed().as_millis()));
        theme::apply(&cc.egui_ctx, init.config.ui.theme, init.config.ui.zoom);
        if init.config.ui.font.is_some() || init.config.ui.mono_font.is_some() {
            fonts::apply(
                &cc.egui_ctx,
                init.config.ui.font.clone(),
                init.config.ui.mono_font.clone(),
            );
        }
        let saved = init.config.clone();
        #[allow(unused_mut)]
        let mut app = Self {
            started: Some(init.started),
            emblem: theme::emblem_texture(&cc.egui_ctx, 40.0),
            sup: init.supervisor,
            config: init.config,
            saved,
            config_path: init.config_path,
            rename_buf: init.profile_name.clone(),
            selected: init.profile_name,
            running_profile: None,
            overrides: init.overrides,
            dhcp_fallback: false,
            tab: Tab::Dashboard,
            interfaces: net::list_ipv4_interfaces().unwrap_or_default(),
            status: None,
            logs: Vec::new(),
            log_next: 0,
            log_hidden: HashSet::new(),
            log_search: String::new(),
            log_follow: true,
            syslog: Vec::new(),
            syslog_next: 0,
            syslog_show: [true; 3],
            syslog_source: String::new(),
            syslog_search: String::new(),
            syslog_follow: true,
            diag_rx: None,
            diag_report: None,
            diag_started: None,
            whitelist_buf: String::new(),
            font_catalog: fonts::FontCatalog::default(),
            whitelist_profile: String::new(),
            new_iso: String::new(),
            new_rule: (String::new(), String::new()),
            help_search: String::new(),
            help_chapter: 0,
            download_rx: None,
        };
        #[cfg(debug_assertions)]
        app.apply_debug_env();
        app
    }

    /// Nur Debug-Builds: `TFTP_NG_DEBUG=start,services` wählt den Start-Tab und startet
    /// die Dienste – für automatisierte Screenshots ohne Maus-Fernsteuerung.
    #[cfg(debug_assertions)]
    fn apply_debug_env(&mut self) {
        let Ok(spec) = std::env::var("TFTP_NG_DEBUG") else {
            return;
        };
        for part in spec.split(',').map(str::trim) {
            match part {
                "start" => self.start(),
                "services" => self.tab = Tab::Services,
                "dhcp" => self.tab = Tab::Dhcp,
                "syslog" => self.tab = Tab::Syslog,
                "diag" => self.tab = Tab::Diag,
                "settings" => self.tab = Tab::Settings,
                "help" => self.tab = Tab::Help,
                _ => {
                    if let Some(n) = part.strip_prefix("help=").and_then(|n| n.parse().ok()) {
                        self.tab = Tab::Help;
                        self.help_chapter = n;
                    }
                }
            }
        }
    }

    /// Lädt iPXE/wimboot in einem eigenen Thread; das Ergebnis holt [`Self::poll_ipxe_download`].
    fn start_ipxe_download(&mut self, root: PathBuf, plan: Vec<crate::fetch::BootDownload>) {
        let (tx, rx) = std::sync::mpsc::channel();
        tracing::info!(target: "core", "{}", crate::trf!(
            "Lade {} Bootdateien nach {}",
            "Downloading {} boot files to {}",
            plan.len(),
            root.display()
        ));
        std::thread::spawn(move || {
            let _ = tx.send(crate::fetch::download_all(&root, &plan));
        });
        self.download_rx = Some(rx);
    }

    fn poll_ipxe_download(&mut self) {
        let Some(rx) = &self.download_rx else {
            return;
        };
        let results = match rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        self.download_rx = None;
        let mut failed = Vec::new();
        let mut written = 0usize;
        for (name, res) in &results {
            match res {
                Ok(crate::fetch::Fetched::Written { path, size }) => {
                    written += 1;
                    tracing::info!(target: "core", "{}", crate::trf!(
                        "Heruntergeladen: {} ({})",
                        "Downloaded: {} ({})",
                        path.display(),
                        crate::servers::human_bytes(*size)
                    ))
                }
                Ok(crate::fetch::Fetched::Kept(path)) => {
                    tracing::info!(target: "core", "{}", crate::trf!(
                        "Vorhanden, nicht ersetzt: {}",
                        "Exists, not replaced: {}",
                        path.display()
                    ))
                }
                Err(e) => {
                    tracing::warn!(target: "core", "{}", crate::trf!(
                        "Download von {name} fehlgeschlagen: {e:#}",
                        "Download of {name} failed: {e:#}"
                    ));
                    failed.push(name.as_str());
                }
            }
        }
        if failed.is_empty() && !results.is_empty() {
            self.set_status(
                crate::trf!(
                    "{} Bootdateien heruntergeladen, {} vorhandene behalten",
                    "{} boot files downloaded, {} existing ones kept",
                    written,
                    results.len() - written
                ),
                false,
            );
        } else {
            let names = failed.join(", ");
            self.set_status(
                crate::trf!(
                    "Download fehlgeschlagen: {names} (Details im Log)",
                    "Download failed: {names} (details in the log)"
                ),
                true,
            );
        }
    }

    fn base_dir(&self) -> PathBuf {
        self.config_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn profile(&self) -> &Profile {
        &self.config.profiles[&self.selected]
    }

    fn profile_mut(&mut self) -> &mut Profile {
        self.config
            .profiles
            .get_mut(&self.selected)
            .expect("ausgewähltes Profil existiert")
    }

    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some(Status {
            text: text.into(),
            error,
            at: Instant::now(),
        });
    }

    fn is_dirty(&self) -> bool {
        self.config != self.saved || self.config.active_profile != self.selected
    }

    /// Holt neue Logs/Syslog-Meldungen und erkennt einen abgelaufenen Auto-Shutdown.
    fn pump(&mut self) {
        let new = self.sup.logs.since(self.log_next);
        if let Some(last) = new.last() {
            self.log_next = last.seq + 1;
        }
        self.logs.extend(new);
        if self.logs.len() > MAX_LOG_ROWS {
            let excess = self.logs.len() - MAX_LOG_ROWS;
            self.logs.drain(..excess);
        }

        let new = self.sup.state.syslog.since(self.syslog_next);
        if let Some(last) = new.last() {
            self.syslog_next = last.seq + 1;
        }
        self.syslog.extend(new);
        if self.syslog.len() > MAX_LOG_ROWS {
            let excess = self.syslog.len() - MAX_LOG_ROWS;
            self.syslog.drain(..excess);
        }

        self.poll_ipxe_download();

        if self.sup.poll() {
            self.running_profile = None;
            self.set_status(
                crate::tr!(
                    "Auto-Shutdown: alle Dienste wurden beendet",
                    "Auto-shutdown: all services were stopped"
                ),
                false,
            );
        }
        if let Some(rx) = self.diag_rx.as_mut()
            && let Ok(report) = rx.try_recv()
        {
            self.diag_rx = None;
            self.diag_report = Some(report);
        }
    }

    fn start(&mut self) {
        let rc = RunConfig {
            profile_name: self.selected.clone(),
            profile: self.profile().clone(),
            base_dir: self.base_dir(),
        };
        match self.sup.start(&rc) {
            Ok(report) => {
                self.dhcp_fallback = report.dhcp_proxy_fallback;
                self.running_profile = Some((rc.profile_name.clone(), rc.profile));
                if report.started.is_empty() && report.failed.is_empty() {
                    self.set_status(
                        crate::tr!(
                            "Im Profil ist kein Dienst aktiviert",
                            "No service is enabled in this profile"
                        ),
                        true,
                    );
                    self.sup.stop();
                    self.running_profile = None;
                } else if report.failed.is_empty() {
                    let names: Vec<_> = report.started.iter().map(|(k, _)| k.label()).collect();
                    let mut msg = crate::trf!("Gestartet: {}", "Started: {}", names.join(", "));
                    for w in &report.warnings {
                        msg.push_str(" – ");
                        msg.push_str(w);
                    }
                    self.set_status(msg, !report.warnings.is_empty());
                } else {
                    let errs: Vec<_> = report
                        .failed
                        .iter()
                        .map(|(k, e)| format!("{k}: {e}"))
                        .collect();
                    self.set_status(
                        crate::trf!(
                            "Fehler beim Start – {}",
                            "Error on start – {}",
                            errs.join(" | ")
                        ),
                        true,
                    );
                }
            }
            Err(e) => self.set_status(
                crate::trf!("Start fehlgeschlagen: {e:#}", "Start failed: {e:#}"),
                true,
            ),
        }
    }

    fn stop(&mut self) {
        self.sup.stop();
        self.running_profile = None;
        self.dhcp_fallback = false;
        self.set_status(
            crate::tr!("Alle Dienste gestoppt", "All services stopped"),
            false,
        );
    }

    fn save(&mut self) {
        self.config.active_profile = self.selected.clone();
        if let Err(e) = self.config.validate() {
            self.set_status(
                crate::trf!("Nicht gespeichert: {e:#}", "Not saved: {e:#}"),
                true,
            );
            return;
        }
        let mut to_save = self.config.clone();
        if let Some(o) = &self.overrides {
            o.strip(&mut to_save);
        }
        match to_save.save(&self.config_path) {
            Ok(()) => {
                self.saved = self.config.clone();
                self.set_status(
                    crate::trf!("Gespeichert: {}", "Saved: {}", self.config_path.display()),
                    false,
                );
            }
            Err(e) => self.set_status(
                crate::trf!("Speichern fehlgeschlagen: {e:#}", "Save failed: {e:#}"),
                true,
            ),
        }
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        // Zeile 1: Logo, Dienst-Status, Start/Stopp
        ui.horizontal(|ui| {
            if let Some(tex) = &self.emblem {
                ui.add(egui::Image::new((tex.id(), vec2(24.0, 24.0))));
            }
            ui.label(
                RichText::new(crate::DISPLAY_NAME)
                    .size(17.0)
                    .strong()
                    .color(theme::p().strong),
            );
            ui.label(RichText::new(crate::VERSION).color(theme::p().dim));
            ui.add_space(16.0);
            self.service_chips(ui);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let running = self.sup.is_running();
                let (label, fill) = if running {
                    (
                        crate::tr!("Dienste stoppen", "Stop services"),
                        theme::p().red_fill,
                    )
                } else {
                    (
                        crate::tr!("Dienste starten", "Start services"),
                        theme::p().green_fill,
                    )
                };
                let btn = Button::new(RichText::new(label).color(theme::on(fill)))
                    .fill(fill)
                    .min_size(vec2(130.0, 28.0));
                if ui.add(btn).clicked() {
                    if running { self.stop() } else { self.start() }
                }
                if let Some(rem) = self.sup.remaining() {
                    let color = if rem < Duration::from_secs(120) {
                        theme::p().yellow
                    } else {
                        theme::p().muted
                    };
                    ui.label(
                        RichText::new(crate::trf!(
                            "Auto-Stopp in {}",
                            "Auto-stop in {}",
                            format_remaining(rem)
                        ))
                        .color(color),
                    );
                }
            });
        });
        ui.add_space(6.0);

        // Zeile 2: Profil und Interface
        ui.horizontal(|ui| {
            ui.label(crate::tr!("Profil", "Profile"));
            let before = self.selected.clone();
            egui::ComboBox::from_id_salt("profile")
                .width(170.0)
                .selected_text(self.selected.as_str())
                .show_ui(ui, |ui| {
                    for (name, p) in &self.config.profiles {
                        ui.selectable_value(&mut self.selected, name.clone(), name.as_str())
                            .on_hover_text(p.display_description());
                    }
                })
                .response
                .accessible_name(crate::tr!("Profil", "Profile"));
            if self.selected != before {
                self.rename_buf = self.selected.clone();
            }
            self.profile_menu(ui);
            let dirty = self.is_dirty();
            if ui
                .add_enabled(dirty, Button::new(crate::tr!("Speichern", "Save")))
                .on_hover_text(crate::tr!(
                    "Alle Profile in tftp-ng.toml speichern",
                    "Save all profiles to tftp-ng.toml"
                ))
                .clicked()
            {
                self.save();
            }
            ui.separator();

            ui.label("Interface");
            let current = self.profile().interface;
            let text = if current.is_unspecified() {
                crate::tr!("Alle (0.0.0.0)", "All (0.0.0.0)").to_string()
            } else {
                self.interfaces
                    .iter()
                    .find(|i| i.addr == current)
                    .map(|i| format!("{} ({})", i.addr, i.name))
                    .unwrap_or_else(|| {
                        crate::trf!("{current} (nicht vorhanden!)", "{current} (not present!)")
                    })
            };
            let mut chosen = current;
            egui::ComboBox::from_id_salt("iface")
                .width(300.0)
                .selected_text(text)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut chosen,
                        std::net::Ipv4Addr::UNSPECIFIED,
                        crate::tr!("Alle (0.0.0.0)", "All (0.0.0.0)"),
                    );
                    for i in &self.interfaces {
                        ui.selectable_value(
                            &mut chosen,
                            i.addr,
                            format!("{} ({})", i.addr, i.name),
                        );
                    }
                })
                .response
                .accessible_name("Interface");
            if chosen != current {
                self.profile_mut().interface = chosen;
            }
            if ui
                .button(crate::tr!("Neu einlesen", "Refresh"))
                .on_hover_text(crate::tr!("Interfaces neu einlesen", "Rescan interfaces"))
                .clicked()
            {
                self.interfaces = net::list_ipv4_interfaces().unwrap_or_default();
            }
        });

        // Zeile 3: Root-Verzeichnis und Auto-Shutdown
        ui.horizontal(|ui| {
            ui.label("Root");
            let base = self.base_dir();
            let mut root = self.profile().root_dir.clone();
            if widgets::path_field(ui, "root", "Root", &mut root, 360.0) {
                self.profile_mut().root_dir = root;
            }
            if ui
                .button("…")
                .on_hover_text(crate::tr!("Verzeichnis wählen", "Choose directory"))
                .accessible_name(crate::tr!(
                    "Root-Verzeichnis wählen",
                    "Choose root directory"
                ))
                .clicked()
            {
                let start = self.profile().resolved_root(&base);
                if let Some(dir) = rfd::FileDialog::new().set_directory(&start).pick_folder() {
                    // Innerhalb des Programmordners relativ speichern (portabel).
                    let rel = dir
                        .strip_prefix(&base)
                        .map(Path::to_path_buf)
                        .unwrap_or(dir);
                    self.profile_mut().root_dir = rel;
                }
            }
            if ui
                .button(crate::tr!("Öffnen", "Open"))
                .on_hover_text(crate::tr!("Im Dateimanager öffnen", "Open in file manager"))
                .clicked()
            {
                let dir = self.profile().resolved_root(&base);
                let res =
                    std::fs::create_dir_all(&dir).and_then(|_| widgets::open_in_file_manager(&dir));
                if let Err(e) = res {
                    self.set_status(crate::trf!("Dateimanager: {e}", "File manager: {e}"), true);
                }
            }
            ui.separator();

            ui.label(crate::tr!("Auto-Stopp", "Auto-stop"));
            let mut minutes = self.profile().auto_shutdown_minutes;
            let label = |m: u32| {
                if m == 0 {
                    crate::tr!("Aus", "Off").to_string()
                } else {
                    format!("{m} min")
                }
            };
            egui::ComboBox::from_id_salt("autostop")
                .width(80.0)
                .selected_text(label(minutes))
                .show_ui(ui, |ui| {
                    for m in SHUTDOWN_CHOICES {
                        ui.selectable_value(&mut minutes, m, label(m));
                    }
                })
                .response
                .accessible_name(crate::tr!("Auto-Stopp", "Auto-stop"));
            if minutes != self.profile().auto_shutdown_minutes {
                self.profile_mut().auto_shutdown_minutes = minutes;
                if self.sup.is_running() {
                    self.sup.set_auto_shutdown(minutes);
                }
            }
        });
    }

    fn profile_menu(&mut self, ui: &mut Ui) {
        ui.menu_button(crate::tr!("Verwalten…", "Manage…"), |ui| {
            ui.set_min_width(280.0);
            ui.label(RichText::new(crate::tr!("Profil verwalten", "Manage profile")).strong());
            ui.horizontal(|ui| {
                ui.label("Name");
                widgets::text_field(ui, "Name", &mut self.rename_buf, 160.0);
            });
            let mut desc = self.profile().display_description().to_string();
            ui.horizontal(|ui| {
                ui.label(crate::tr!("Beschreibung", "Description"));
                if widgets::text_field(
                    ui,
                    crate::tr!("Beschreibung", "Description"),
                    &mut desc,
                    200.0,
                ) {
                    self.profile_mut().description = desc;
                }
            });
            let name = self.rename_buf.trim().to_string();
            let valid = !name.is_empty() && !name.contains(['.', '"', '[', ']']);
            ui.horizontal(|ui| {
                let taken = self.config.profiles.contains_key(&name);
                if ui
                    .add_enabled(
                        valid && !taken,
                        Button::new(crate::tr!("Umbenennen", "Rename")),
                    )
                    .clicked()
                {
                    if let Some(p) = self.config.profiles.remove(&self.selected) {
                        self.config.profiles.insert(name.clone(), p);
                        if self.config.active_profile == self.selected {
                            self.config.active_profile = name.clone();
                        }
                        self.selected = name.clone();
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(
                        valid && !taken,
                        Button::new(crate::tr!("Als Kopie anlegen", "Create as copy")),
                    )
                    .clicked()
                {
                    let copy = self.profile().clone();
                    self.config.profiles.insert(name.clone(), copy);
                    self.selected = name.clone();
                    ui.close();
                }
                let can_delete = self.config.profiles.len() > 1;
                if ui
                    .add_enabled(
                        can_delete,
                        Button::new(
                            RichText::new(crate::tr!("Löschen", "Delete")).color(theme::p().red),
                        ),
                    )
                    .clicked()
                {
                    self.config.profiles.remove(&self.selected);
                    self.selected = self
                        .config
                        .profiles
                        .keys()
                        .next()
                        .cloned()
                        .unwrap_or_default();
                    if !self
                        .config
                        .profiles
                        .contains_key(&self.config.active_profile)
                    {
                        self.config.active_profile = self.selected.clone();
                    }
                    self.rename_buf = self.selected.clone();
                    ui.close();
                }
            });
            hint(
                ui,
                crate::tr!(
                    "Änderungen werden erst mit „Speichern“ in die Datei geschrieben.",
                    "Changes are written to the file only when you click “Save”."
                ),
            );
        });
    }

    fn service_chips(&self, ui: &mut Ui) {
        let p = self.profile();
        let enabled = [
            (ServiceKind::Tftp, p.tftp.enabled),
            (ServiceKind::Http, p.http.enabled),
            (ServiceKind::Syslog, p.syslog.enabled),
            (ServiceKind::Dhcp, p.dhcp.enabled),
        ];
        for (kind, on) in enabled {
            let status = self.sup.state.status(kind);
            let (filled, color, tip) = match &status {
                ServiceStatus::Running(addr) => (
                    true,
                    theme::p().green,
                    crate::trf!("läuft: {addr}", "running: {addr}"),
                ),
                ServiceStatus::Failed(e) => (
                    true,
                    theme::p().red,
                    crate::trf!("Fehler: {e}", "Error: {e}"),
                ),
                ServiceStatus::Stopped if on => (
                    false,
                    theme::p().muted,
                    crate::tr!("aktiviert, gestoppt", "enabled, stopped").to_string(),
                ),
                ServiceStatus::Stopped => (
                    false,
                    theme::p().dim,
                    crate::tr!("im Profil deaktiviert", "disabled in profile").to_string(),
                ),
            };
            let text_color = if on || matches!(status, ServiceStatus::Running(_)) {
                theme::p().text
            } else {
                theme::p().dim
            };
            widgets::dot(ui, color, filled).on_hover_text(&tip);
            ui.label(RichText::new(theme::service_name(kind)).color(text_color))
                .on_hover_text(&tip);
            ui.add_space(10.0);
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        // Rechts feste Infos, die Statusmeldung bekommt links den restlichen Platz.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("v{}", crate::VERSION))
                    .small()
                    .color(theme::p().dim),
            );
            let file = self
                .config_path
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            ui.label(
                RichText::new(file)
                    .small()
                    .monospace()
                    .color(theme::p().dim),
            )
            .on_hover_text(self.config_path.display().to_string());
            if self.is_dirty() {
                ui.label(
                    RichText::new(crate::tr!("ungespeicherte Änderungen", "unsaved changes"))
                        .small()
                        .color(theme::p().yellow),
                );
            }
            if let Some((name, p)) = &self.running_profile
                && (name != &self.selected || p != self.profile())
                && self.sup.is_running()
            {
                ui.label(
                    RichText::new(crate::trf!(
                        "läuft mit Profil '{name}' – Änderungen gelten nach Neustart",
                        "running with profile '{name}' – changes apply after restart"
                    ))
                    .small()
                    .color(theme::p().yellow),
                );
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if let Some(s) = &self.status {
                    let faded = !s.error && s.at.elapsed() > Duration::from_secs(20);
                    let color = if s.error {
                        theme::p().red
                    } else if faded {
                        theme::p().muted
                    } else {
                        theme::p().green
                    };
                    ui.add(egui::Label::new(RichText::new(&s.text).color(color)).truncate())
                        .on_hover_text(&s.text);
                }
            });
        });
    }
}

impl eframe::App for GuiApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.pump();
        if let Some(t) = self.started.take() {
            tracing::info!(target: "core", "{}", crate::trf!("GUI bereit nach {} ms", "GUI ready after {} ms", t.elapsed().as_millis()));
        }
        if ui.ctx().input(|i| i.key_pressed(egui::Key::F1)) {
            self.tab = Tab::Help;
        }

        egui::Panel::top("top")
            .frame(
                egui::Frame::new()
                    .fill(theme::p().bg_bar)
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(theme::p().bg_bar)
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::p().bg)
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| {
                // Tabs als Reiter: Der aktive hat eine Fläche, fette Schrift und eine kräftige
                // Linie darunter, damit er auch ohne Farbunterscheidung erkennbar ist.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for tab in Tab::ALL {
                        let selected = self.tab == tab;
                        let mut text = RichText::new(tab.label()).color(if selected {
                            theme::p().strong
                        } else {
                            theme::p().muted
                        });
                        if selected {
                            text = text.strong();
                        }
                        let mut button =
                            Button::new(text).frame(selected).min_size(vec2(0.0, 28.0));
                        // `fill` und `stroke` erzwingen bei egui den Rahmen – nur der aktive Reiter bekommt ihn.
                        if selected {
                            button = button.fill(theme::p().surface).stroke(egui::Stroke::NONE);
                        }
                        let resp = ui.add(button);
                        if selected {
                            let r = resp.rect;
                            ui.painter().line_segment(
                                [
                                    r.left_bottom() + vec2(0.0, 2.0),
                                    r.right_bottom() + vec2(0.0, 2.0),
                                ],
                                egui::Stroke::new(3.0, theme::p().accent),
                            );
                        }
                        if resp.clicked() {
                            self.tab = tab;
                        }
                        ui.add_space(10.0);
                    }
                });
                ui.add_space(2.0);
                ui.separator();
                match self.tab {
                    Tab::Dashboard => dashboard::show(self, ui),
                    Tab::Services => services::show(self, ui),
                    Tab::Dhcp => dhcp::show(self, ui),
                    Tab::Syslog => syslog::show(self, ui),
                    Tab::Diag => diag::show(self, ui),
                    Tab::Settings => settings::show(self, ui),
                    Tab::Help => help::show(self, ui),
                }
            });

        let interval =
            if self.sup.is_running() || self.diag_rx.is_some() || self.download_rx.is_some() {
                250
            } else {
                1000
            };
        ui.ctx()
            .request_repaint_after(Duration::from_millis(interval));
    }
}
