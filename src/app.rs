//! Headless-Betrieb: Dienste starten und laufen lassen bis Ctrl+C, Stopp oder Auto-Shutdown.

use anyhow::{Context, Result, bail};
use tracing::{info, warn};

use crate::net;
use crate::supervisor::{RunConfig, Supervisor};

/// Warnt, wenn die konfigurierte Interface-Adresse lokal nicht existiert.
pub fn check_interface(rc: &RunConfig) {
    let ip = rc.profile.interface;
    if ip.is_unspecified() {
        return;
    }
    match net::find_interface(ip) {
        Ok(Some(iface)) => info!(target: "core", "Interface: {iface}"),
        Ok(None) => {
            warn!(target: "core", "Interface-Adresse {ip} ist auf diesem System nicht vorhanden")
        }
        Err(e) => warn!(target: "core", "Interface-Prüfung fehlgeschlagen: {e:#}"),
    }
}

pub fn run_headless(sup: &Supervisor, rc: &RunConfig) -> Result<()> {
    check_interface(rc);
    let report = sup.start(rc)?;
    if report.started.is_empty() {
        if report.failed.is_empty() {
            bail!("Im Profil '{}' ist kein Dienst aktiviert", rc.profile_name);
        }
        bail!("Kein Dienst konnte gestartet werden");
    }
    let token = sup.token().context("Dienste laufen nicht")?;
    sup.runtime().block_on(async {
        tokio::select! {
            r = tokio::signal::ctrl_c() => {
                if let Err(e) = r {
                    warn!(target: "core", "Ctrl+C-Handler nicht verfügbar: {e}");
                    token.cancelled().await;
                } else {
                    info!(target: "core", "Ctrl+C empfangen, beende Dienste");
                }
            }
            _ = token.cancelled() => {}
        }
    });
    sup.stop();
    info!(target: "core", "tftp-NG beendet");
    Ok(())
}
