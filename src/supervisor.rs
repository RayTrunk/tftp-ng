//! Startet/stoppt alle Dienste eines Profils und verwaltet den Auto-Shutdown.
//! Wird vom Headless-Modus und von der GUI gemeinsam genutzt.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::config::{DhcpConfig, DhcpMode, Profile};
use crate::diag;
use crate::logging::LogBuffer;
use crate::net;
use crate::security::ClientFilter;
use crate::servers::ServiceKind;
use crate::servers::dhcp::{DhcpContext, DhcpServer, PXE_PORT, SERVER_PORT};
use crate::servers::http::{HttpContext, HttpServer};
use crate::servers::syslog::{SaveFile, SyslogServer};
use crate::servers::tftp::{TftpContext, TftpServer};
use crate::shutdown::{ShutdownController, format_remaining};
use crate::state::{ServiceStatus, SharedState, lock};
use crate::vfs::Vfs;
use crate::vfs::bootmenu::BootMenu;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proto {
    Udp,
    Tcp,
}

/// Was gestartet werden soll.
#[derive(Debug, Clone)]
pub struct RunConfig {
    pub profile_name: String,
    pub profile: Profile,
    /// Basis für relative Pfade (Verzeichnis der Konfigurationsdatei).
    pub base_dir: PathBuf,
}

impl RunConfig {
    pub fn root_dir(&self) -> PathBuf {
        self.profile.resolved_root(&self.base_dir)
    }

    pub fn upload_dir(&self) -> PathBuf {
        self.profile.resolved_upload_dir(&self.base_dir)
    }
}

#[derive(Debug, Default)]
pub struct StartReport {
    pub started: Vec<(ServiceKind, String)>,
    pub failed: Vec<(ServiceKind, String)>,
    /// Hinweise, die der Nutzer sehen sollte (z. B. automatischer Wechsel auf ProxyDHCP).
    pub warnings: Vec<String>,
    /// Full-DHCP wurde wegen eines fremden DHCP-Servers als ProxyDHCP gestartet.
    pub dhcp_proxy_fallback: bool,
}

/// Wartezeit des Rogue-DHCP-Scans vor dem Start im Full-Modus.
const ROGUE_SCAN_WAIT: Duration = Duration::from_secs(2);

struct Running {
    shutdown: ShutdownController,
    tasks: Vec<JoinHandle<()>>,
    ports: Vec<(Proto, u16)>,
}

pub struct Supervisor {
    rt: Handle,
    pub state: Arc<SharedState>,
    pub logs: LogBuffer,
    run: Mutex<Option<Running>>,
}

/// Ermittelt die Server-Adresse, wenn auf `0.0.0.0` gebunden wird.
pub fn effective_server_ip(profile: &Profile) -> Ipv4Addr {
    if !profile.interface.is_unspecified() {
        return profile.interface;
    }
    let list = net::list_ipv4_interfaces().unwrap_or_default();
    // Im Full-Modus das Interface wählen, in dessen Netz der Pool liegt.
    if profile.dhcp.mode == DhcpMode::Full
        && let Some(i) = list
            .iter()
            .find(|i| !i.is_loopback && i.contains(profile.dhcp.pool_start))
    {
        return i.addr;
    }
    list.iter()
        .find(|i| !i.is_loopback)
        .map(|i| i.addr)
        .unwrap_or(Ipv4Addr::LOCALHOST)
}

fn bind_hint(e: &std::io::Error, port: u16) -> String {
    match e.kind() {
        std::io::ErrorKind::AddrInUse => crate::trf!(
            "Port {port} ist bereits belegt ({e})",
            "Port {port} is already in use ({e})"
        ),
        std::io::ErrorKind::PermissionDenied if cfg!(unix) && port < 1024 => {
            crate::trf!(
                "Keine Berechtigung für Port {port} – Root oder CAP_NET_BIND_SERVICE nötig ({e})",
                "No permission for port {port} – root or CAP_NET_BIND_SERVICE required ({e})"
            )
        }
        std::io::ErrorKind::PermissionDenied => crate::trf!(
            "Zugriff auf Port {port} verweigert ({e})",
            "Access to port {port} denied ({e})"
        ),
        std::io::ErrorKind::AddrNotAvailable => crate::trf!(
            "Interface-Adresse nicht vorhanden ({e})",
            "Interface address not available ({e})"
        ),
        _ => e.to_string(),
    }
}

impl Supervisor {
    pub fn new(rt: Handle, logs: LogBuffer) -> Self {
        Self {
            rt,
            state: SharedState::new(),
            logs,
            run: Mutex::new(None),
        }
    }

    pub fn runtime(&self) -> &Handle {
        &self.rt
    }

    /// Sucht vor dem Start im Full-Modus nach fremden DHCP-Servern. Antwortet einer, wird für
    /// diese Sitzung auf ProxyDHCP umgeschaltet: Adressen vergibt dann nur der vorhandene Server,
    /// tftp-NG liefert weiterhin die PXE-Bootinformationen. `Ok(Some(..))` = Hinweis für den Nutzer.
    /// Scheitert der Scan, wird DHCP nicht gestartet (`Err`): ungeprüft keine Adressvergabe.
    fn rogue_guard(
        &self,
        cfg: &mut DhcpConfig,
        server_ip: Ipv4Addr,
    ) -> std::result::Result<Option<String>, String> {
        let device = net::find_interface(server_ip)
            .ok()
            .flatten()
            .map(|i| i.name);
        info!(target: "dhcp", "{}", crate::trf!(
            "Suche nach fremden DHCP-Servern über {server_ip} …",
            "Scanning for foreign DHCP servers via {server_ip} …"
        ));
        match self.rt.block_on(diag::scan_dhcp(
            server_ip,
            device.as_deref(),
            ROGUE_SCAN_WAIT,
        )) {
            Ok(offers) => {
                let foreign = diag::foreign_dhcp_servers(&offers, server_ip);
                if foreign.is_empty() {
                    info!(target: "dhcp", "{}", crate::tr!(
                        "Kein fremder DHCP-Server gefunden – Standard-DHCP wird gestartet",
                        "No foreign DHCP server found – starting standard DHCP"
                    ));
                    return Ok(None);
                }
                cfg.mode = DhcpMode::Proxy;
                let list: Vec<String> = foreign
                    .iter()
                    .map(|ip| format!("{ip}: {}", diag::identify_dhcp_server(*ip)))
                    .collect();
                let msg = crate::trf!(
                    "Fremder DHCP-Server aktiv ({}) – auf ProxyDHCP umgeschaltet, es werden keine IP-Adressen vergeben",
                    "Foreign DHCP server active ({}) – switched to ProxyDHCP, no IP addresses will be assigned",
                    list.join(", ")
                );
                warn!(target: "dhcp", "{msg}");
                Ok(Some(msg))
            }
            Err(e) => Err(crate::trf!(
                "Prüfung auf fremde DHCP-Server nicht möglich ({e}) – Standard-DHCP nicht gestartet. ProxyDHCP verwenden oder den Schutz (rogue_guard) abschalten.",
                "Cannot check for foreign DHCP servers ({e}) – standard DHCP not started. Use ProxyDHCP or disable the guard (rogue_guard)."
            )),
        }
    }

    /// Startet alle aktivierten Dienste. Ein laufender Satz wird vorher gestoppt.
    /// Einzelne Bind-Fehler brechen nicht ab, sondern landen im [`StartReport`].
    pub fn start(&self, rc: &RunConfig) -> Result<StartReport> {
        self.stop();
        let p = &rc.profile;
        p.validate()
            .context(crate::tr!("Profil ungültig", "Invalid profile"))?;

        let root = rc.root_dir();
        std::fs::create_dir_all(&root).with_context(|| {
            crate::trf!(
                "Root-Verzeichnis {} nicht anlegbar",
                "Cannot create root directory {}",
                root.display()
            )
        })?;
        if p.templates.enabled {
            create_sample_templates(&root, &p.templates.rules);
        }
        let upload_dir = rc.upload_dir();
        if (p.tftp.enabled && p.tftp.allow_write) || (p.http.enabled && p.http.allow_upload) {
            std::fs::create_dir_all(&upload_dir).with_context(|| {
                crate::trf!(
                    "Upload-Verzeichnis {} nicht anlegbar",
                    "Cannot create upload directory {}",
                    upload_dir.display()
                )
            })?;
        }

        let templates = if p.templates.enabled {
            p.templates.rules.clone()
        } else {
            Vec::new()
        };
        let (mut vfs, warnings) = Vfs::new(&root, &p.iso_mounts, templates)?;
        for w in warnings {
            warn!(target: "core", "{w}");
        }
        for name in vfs.iso_names() {
            info!(target: "core", "{}", crate::trf!(
                "ISO eingebunden: /iso/{name}/",
                "ISO mounted: /iso/{name}/"
            ));
        }
        let boot_menu = (p.http.enabled && p.http.boot_menu).then(|| BootMenu {
            script: p.dhcp.boot.ipxe_script.clone(),
            http_port: p.http.port,
            windows_share: Some(p.http.windows_share.clone()).filter(|s| !s.is_empty()),
        });
        if let Some(menu) = &boot_menu {
            let bootable = vfs.enable_boot_menu(menu.clone());
            if !bootable.is_empty() {
                info!(
                    target: "core",
                    "{}",
                    crate::trf!(
                        "Live-ISO erkannt ({}) – fehlt {}, wird ein Bootmenü erzeugt",
                        "Live ISO detected ({}) – if {} is missing, a boot menu is generated",
                        bootable.join(", "),
                        menu.script
                    )
                );
            }
        }
        let vfs = Arc::new(vfs);
        let filter = ClientFilter::new(p.security.allowed_clients.clone());
        let bind_ip = IpAddr::V4(p.interface);
        let shutdown = ShutdownController::new();
        let state = self.state.clone();

        let _guard = self.rt.enter();
        let mut report = StartReport::default();
        let mut warnings = Vec::new();
        let mut dhcp_fallback = false;
        let mut tasks = vec![shutdown.spawn_timer()];
        let mut ports = Vec::new();
        let mut record = |kind: ServiceKind, r: std::result::Result<String, String>| match r {
            Ok(addr) => {
                info!(target: "core", "{}", crate::trf!(
                    "{kind} gestartet: {addr}",
                    "{kind} started: {addr}"
                ));
                state.set_status(kind, ServiceStatus::Running(addr.clone()));
                report.started.push((kind, addr));
            }
            Err(e) => {
                error!(target: "core", "{}", crate::trf!(
                    "{kind} konnte nicht starten: {e}",
                    "{kind} failed to start: {e}"
                ));
                state.set_status(kind, ServiceStatus::Failed(e.clone()));
                report.failed.push((kind, e));
            }
        };

        for kind in ServiceKind::ALL {
            self.state.set_status(kind, ServiceStatus::Stopped);
        }

        let mut http_base = None;
        if p.http.enabled {
            let ctx = HttpContext {
                vfs: vfs.clone(),
                upload_dir: upload_dir.clone(),
                allow_upload: p.http.allow_upload,
                allow_overwrite: p.allow_overwrite,
                max_upload: p.max_upload_bytes(),
                filter: filter.clone(),
                state: self.state.clone(),
            };
            let http_vfs = match &p.http.root_dir {
                Some(dir) => {
                    let dir = if dir.is_absolute() {
                        dir.clone()
                    } else {
                        rc.base_dir.join(dir)
                    };
                    let rules = if p.templates.enabled {
                        p.templates.rules.clone()
                    } else {
                        Vec::new()
                    };
                    Vfs::new(&dir, &p.iso_mounts, rules).map(|(mut v, _)| {
                        if let Some(menu) = &boot_menu {
                            v.enable_boot_menu(menu.clone());
                        }
                        Arc::new(v)
                    })
                }
                None => Ok(vfs.clone()),
            };
            let r = match http_vfs {
                Ok(v) => self
                    .rt
                    .block_on(HttpServer::bind(
                        SocketAddr::new(bind_ip, p.http.port),
                        HttpContext { vfs: v, ..ctx },
                    ))
                    .map_err(|e| bind_hint(&e, p.http.port))
                    .map(|srv| {
                        let addr = srv.local_addr().map(|a| a.to_string()).unwrap_or_default();
                        tasks.push(self.rt.spawn(srv.run(shutdown.token())));
                        ports.push((Proto::Tcp, p.http.port));
                        http_base =
                            Some(format!("http://{}:{}", effective_server_ip(p), p.http.port));
                        format!("tcp://{addr}")
                    }),
                Err(e) => Err(crate::trf!(
                    "HTTP-Root ungültig: {e}",
                    "Invalid HTTP root: {e}"
                )),
            };
            record(ServiceKind::Http, r);
        }

        if p.tftp.enabled {
            let ctx = TftpContext {
                cfg: p.tftp.clone(),
                vfs: vfs.clone(),
                upload_dir: upload_dir.clone(),
                allow_overwrite: p.allow_overwrite,
                max_upload: p.max_upload_bytes(),
                filter: filter.clone(),
                state: self.state.clone(),
            };
            let r = self
                .rt
                .block_on(TftpServer::bind(SocketAddr::new(bind_ip, p.tftp.port), ctx))
                .map_err(|e| bind_hint(&e, p.tftp.port))
                .map(|srv| {
                    let addr = srv.local_addr().map(|a| a.to_string()).unwrap_or_default();
                    tasks.push(self.rt.spawn(srv.run(shutdown.token())));
                    ports.push((Proto::Udp, p.tftp.port));
                    format!(
                        "udp://{addr} ({}, windowsize ≤ {})",
                        if p.tftp.allow_write {
                            crate::tr!("Lesen + Upload-Jail", "read + upload jail")
                        } else {
                            "read-only"
                        },
                        p.tftp.max_windowsize
                    )
                });
            record(ServiceKind::Tftp, r);
        }

        if p.syslog.enabled {
            let save = p.syslog.save_file.as_ref().map(|f| SaveFile {
                path: if f.is_absolute() {
                    f.clone()
                } else {
                    rc.base_dir.join(f)
                },
                rotate_at: p.syslog.rotate_bytes(),
                keep: p.syslog.keep_files,
            });
            let r = self
                .rt
                .block_on(SyslogServer::bind(
                    SocketAddr::new(bind_ip, p.syslog.port),
                    self.state.clone(),
                    filter.clone(),
                    save,
                ))
                .map_err(|e| bind_hint(&e, p.syslog.port))
                .map(|srv| {
                    let addr = srv.local_addr().map(|a| a.to_string()).unwrap_or_default();
                    tasks.push(self.rt.spawn(srv.run(shutdown.token())));
                    ports.push((Proto::Udp, p.syslog.port));
                    format!("udp://{addr}")
                });
            record(ServiceKind::Syslog, r);
        }

        if p.dhcp.enabled {
            let server_ip = effective_server_ip(p);
            if p.interface.is_unspecified() {
                warn!(
                    target: "dhcp",
                    "{}",
                    crate::trf!(
                        "DHCP an 0.0.0.0 gebunden – verwende {server_ip} als Server-Adresse. Für mehrere Netzwerkkarten bitte ein Interface wählen.",
                        "DHCP bound to 0.0.0.0 – using {server_ip} as server address. With multiple network adapters, please select an interface."
                    )
                );
            }
            let device = net::find_interface(p.interface)
                .ok()
                .flatten()
                .map(|i| i.name);
            let mut cfg = p.dhcp.clone();
            let guard = if cfg.mode == DhcpMode::Full && cfg.rogue_guard {
                self.rogue_guard(&mut cfg, server_ip)
            } else {
                Ok(None)
            };
            let r = match guard {
                Err(msg) => Err(msg),
                Ok(note) => {
                    if let Some(msg) = note {
                        warnings.push(msg);
                        dhcp_fallback = true;
                    }
                    let proxy = cfg.mode == DhcpMode::Proxy;
                    let ctx = DhcpContext {
                        cfg,
                        server_ip,
                        bind_ip: p.interface,
                        device,
                        http_base: http_base.clone(),
                        state: self.state.clone(),
                    };
                    DhcpServer::bind(ctx)
                        .map_err(|e| bind_hint(&e, SERVER_PORT))
                        .map(|srv| {
                            let desc = srv.describe();
                            tasks.push(self.rt.spawn(srv.run(shutdown.token())));
                            ports.push((Proto::Udp, SERVER_PORT));
                            if proxy {
                                ports.push((Proto::Udp, PXE_PORT));
                            }
                            desc
                        })
                }
            };
            record(ServiceKind::Dhcp, r);
        }

        if p.auto_shutdown_minutes > 0 {
            let after = Duration::from_secs(u64::from(p.auto_shutdown_minutes) * 60);
            shutdown.arm(after);
            info!(target: "core", "{}", crate::trf!(
                "Auto-Shutdown in {}",
                "Auto-shutdown in {}",
                format_remaining(after)
            ));
        }
        if !filter.is_restricted() {
            info!(target: "core", "{}", crate::trf!(
                "Profil '{}' aktiv, Root: {}",
                "Profile '{}' active, root: {}",
                rc.profile_name,
                root.display()
            ));
        } else {
            info!(
                target: "core",
                "{}",
                crate::trf!(
                    "Profil '{}' aktiv, Root: {}, Client-Filter: {:?}",
                    "Profile '{}' active, root: {}, client filter: {:?}",
                    rc.profile_name,
                    root.display(),
                    p.security.allowed_clients
                )
            );
        }

        *lock(&self.run) = Some(Running {
            shutdown,
            tasks,
            ports,
        });
        report.warnings = warnings;
        report.dhcp_proxy_fallback = dhcp_fallback;
        Ok(report)
    }

    /// Stoppt alle Dienste und wartet kurz auf deren Ende.
    pub fn stop(&self) {
        let Some(running) = lock(&self.run).take() else {
            return;
        };
        running.shutdown.shutdown_now();
        let tasks = running.tasks;
        let _ = self.rt.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(5),
                futures_util::future::join_all(tasks),
            )
            .await
        });
        self.state.mark_all_stopped();
        info!(target: "core", "{}", crate::tr!("Alle Dienste gestoppt", "All services stopped"));
    }

    /// Räumt auf, wenn der Auto-Shutdown zugeschlagen hat. Liefert `true`, wenn
    /// dabei gestoppt wurde (GUI ruft das zyklisch auf).
    pub fn poll(&self) -> bool {
        let fired = lock(&self.run)
            .as_ref()
            .is_some_and(|r| r.shutdown.is_shutdown());
        if fired {
            self.stop();
        }
        fired
    }

    pub fn is_running(&self) -> bool {
        lock(&self.run)
            .as_ref()
            .is_some_and(|r| !r.shutdown.is_shutdown())
    }

    pub fn remaining(&self) -> Option<Duration> {
        lock(&self.run)
            .as_ref()
            .and_then(|r| r.shutdown.remaining())
    }

    /// Countdown zur Laufzeit ändern (`0` = aus).
    pub fn set_auto_shutdown(&self, minutes: u32) {
        if let Some(r) = lock(&self.run).as_ref() {
            if minutes == 0 {
                r.shutdown.disarm();
                info!(target: "core", "{}", crate::tr!(
                    "Auto-Shutdown deaktiviert",
                    "Auto-shutdown disabled"
                ));
            } else {
                r.shutdown.arm(Duration::from_secs(u64::from(minutes) * 60));
                info!(target: "core", "{}", crate::trf!(
                    "Auto-Shutdown in {minutes} Minuten",
                    "Auto-shutdown in {minutes} minutes"
                ));
            }
        }
    }

    /// Token, das bei Stopp oder Auto-Shutdown abbricht (für den Headless-Modus).
    pub fn token(&self) -> Option<CancellationToken> {
        lock(&self.run).as_ref().map(|r| r.shutdown.token())
    }

    /// Von tftp-NG selbst belegte Ports (für den Port-Check der Diagnose).
    pub fn own_ports(&self) -> Vec<(Proto, u16)> {
        lock(&self.run)
            .as_ref()
            .map(|r| r.ports.clone())
            .unwrap_or_default()
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        if let Some(r) = lock(&self.run).take() {
            r.shutdown.shutdown_now();
        }
    }
}

/// Legt fehlende Beispiel-Templates an, auf die eine Regel zeigt (etwa die des Profils
/// `voip-provisioning`). Vorhandene Dateien bleiben unangetastet.
fn create_sample_templates(root: &std::path::Path, rules: &[crate::config::TemplateRule]) {
    use std::path::Component;
    for rule in rules {
        let rel = &rule.template;
        if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
            continue;
        }
        let Some(content) = rel
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(crate::vfs::template::sample)
        else {
            continue;
        };
        let path = root.join(rel);
        if path.exists() {
            continue;
        }
        let res = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, content));
        match res {
            Ok(()) => tracing::info!(target: "core", "{}", crate::trf!(
                "Beispiel-Template angelegt: {}",
                "Sample template created: {}",
                path.display()
            )),
            Err(e) => tracing::warn!(target: "core", "{}", crate::trf!(
                "Beispiel-Template {} nicht anlegbar: {e}",
                "Cannot create sample template {}: {e}",
                path.display()
            )),
        }
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;

    #[test]
    fn start_stop_and_auto_shutdown() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut profile = Profile::default();
        profile.interface = Ipv4Addr::LOCALHOST;
        profile.tftp.port = free_udp_port();
        profile.syslog.enabled = true;
        profile.syslog.port = free_udp_port();
        let rc = RunConfig {
            profile_name: "test".into(),
            profile,
            base_dir: dir.path().to_path_buf(),
        };

        let sup = Supervisor::new(rt.handle().clone(), LogBuffer::new(16));
        let report = sup.start(&rc).unwrap();
        assert_eq!(report.failed, vec![]);
        assert_eq!(report.started.len(), 2);
        assert!(sup.is_running());
        assert!(matches!(
            sup.state.status(ServiceKind::Tftp),
            ServiceStatus::Running(_)
        ));
        assert_eq!(sup.own_ports().len(), 2);

        sup.stop();
        assert!(!sup.is_running());
        assert_eq!(sup.state.status(ServiceKind::Tftp), ServiceStatus::Stopped);

        // Port ist wieder frei → zweiter Start klappt.
        assert!(sup.start(&rc).unwrap().failed.is_empty());
        sup.stop();
    }

    #[test]
    fn bind_conflict_is_reported_not_fatal() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let blocker = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut profile = Profile::default();
        profile.interface = Ipv4Addr::LOCALHOST;
        profile.tftp.port = blocker.local_addr().unwrap().port();
        let rc = RunConfig {
            profile_name: "t".into(),
            profile,
            base_dir: dir.path().to_path_buf(),
        };
        let sup = Supervisor::new(rt.handle().clone(), LogBuffer::new(16));
        let report = sup.start(&rc).unwrap();
        assert_eq!(report.failed.len(), 1);
        assert!(matches!(
            sup.state.status(ServiceKind::Tftp),
            ServiceStatus::Failed(_)
        ));
        sup.stop();
    }

    fn free_udp_port() -> u16 {
        std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    #[test]
    fn sample_templates_are_created_once() {
        let dir = tempfile::tempdir().unwrap();
        let rules = crate::config::Config::default().profiles["voip-provisioning"]
            .templates
            .rules
            .clone();
        create_sample_templates(dir.path(), &rules);
        let xml = dir.path().join("templates/sep-default.cnf.xml");
        assert!(
            std::fs::read_to_string(&xml)
                .unwrap()
                .contains("{{SERVER_IP}}")
        );
        assert!(dir.path().join("templates/default.cfg").exists());
        std::fs::write(&xml, "eigen").unwrap();
        create_sample_templates(dir.path(), &rules);
        assert_eq!(std::fs::read_to_string(&xml).unwrap(), "eigen");
    }
}
