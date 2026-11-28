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
            warn!(target: "core", "{}", crate::trf!(
                "Interface-Adresse {ip} ist auf diesem System nicht vorhanden",
                "Interface address {ip} does not exist on this system"
            ))
        }
        Err(e) => warn!(target: "core", "{}", crate::trf!(
            "Interface-Prüfung fehlgeschlagen: {e:#}",
            "Interface check failed: {e:#}"
        )),
    }
}

pub fn run_headless(sup: &Supervisor, rc: &RunConfig) -> Result<()> {
    check_interface(rc);
    let report = sup.start(rc)?;
    if report.started.is_empty() {
        if report.failed.is_empty() {
            bail!(
                "{}",
                crate::trf!(
                    "Im Profil '{}' ist kein Dienst aktiviert",
                    "No service is enabled in profile '{}'",
                    rc.profile_name
                )
            );
        }
        bail!(
            "{}",
            crate::tr!(
                "Kein Dienst konnte gestartet werden",
                "No service could be started"
            )
        );
    }
    let token = sup.token().context(crate::tr!(
        "Dienste laufen nicht",
        "Services are not running"
    ))?;
    sup.runtime().block_on(async {
        tokio::select! {
            r = tokio::signal::ctrl_c() => {
                if let Err(e) = r {
                    warn!(target: "core", "{}", crate::trf!(
                        "Ctrl+C-Handler nicht verfügbar: {e}",
                        "Ctrl+C handler unavailable: {e}"
                    ));
                    token.cancelled().await;
                } else {
                    info!(target: "core", "{}", crate::tr!(
                        "Ctrl+C empfangen, beende Dienste",
                        "Ctrl+C received, stopping services"
                    ));
                }
            }
            _ = token.cancelled() => {}
        }
    });
    sup.stop();
    info!(target: "core", "{}", crate::tr!("tftp-NG beendet", "tftp-NG stopped"));
    Ok(())
}
