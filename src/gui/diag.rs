//! Tab "Diagnose & Sicherheit": Ein-Klick-Self-Check, IP-Whitelist/Subnetz-Lock, Auto-Shutdown.

use std::time::Instant;

use eframe::egui::{self, RichText, Ui};
use ipnet::IpNet;

use super::widgets::{self, hint, section};
use super::{GuiApp, theme};
use crate::diag::{self, Level};

fn level_color(l: Level) -> egui::Color32 {
    match l {
        Level::Ok => theme::p().green,
        Level::Info => theme::p().accent,
        Level::Warn => theme::p().yellow,
        Level::Error => theme::p().red,
    }
}

fn level_label(l: Level) -> &'static str {
    match l {
        Level::Ok => "OK",
        Level::Info => "Info",
        Level::Warn => crate::tr!("Warnung", "Warning"),
        Level::Error => crate::tr!("Fehler", "Error"),
    }
}

pub fn show(app: &mut GuiApp, ui: &mut Ui) {
    ui.columns(2, |cols| {
        self_check(app, &mut cols[0]);
        security(app, &mut cols[1]);
    });
}

fn self_check(app: &mut GuiApp, ui: &mut Ui) {
    section(
        ui,
        crate::tr!("Netzwerk-Self-Check", "Network self-check"),
        |ui| {
            hint(
                ui,
                crate::tr!(
                    "Rogue-DHCP-Scan (sendet ein DHCPDISCOVER), Port-Konflikte, TFTP-Loopback-Test und Firewall-Freigaben.",
                    "Rogue DHCP scan (sends a DHCPDISCOVER), port conflicts, TFTP loopback test and firewall rules."
                ),
            );
            ui.horizontal(|ui| {
            let running = app.diag_rx.is_some();
            if ui.add_enabled(!running, egui::Button::new(RichText::new(crate::tr!("Self-Check starten", "Start self-check")).strong())).clicked() {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let profile = app.profile().clone();
                let own = app.sup.own_ports();
                let ctx = ui.ctx().clone();
                app.sup.runtime().spawn(async move {
                    let report = diag::run_probe(&profile, &own).await;
                    tracing::info!(target: "diag", "{}", crate::trf!("Self-Check abgeschlossen: {} Prüfungen", "Self-check finished: {} checks", report.checks.len()));
                    let _ = tx.send(report);
                    ctx.request_repaint();
                });
                app.diag_rx = Some(rx);
                app.diag_started = Some(Instant::now());
            }
            if running {
                ui.spinner();
                let secs = app.diag_started.map(|s| s.elapsed().as_secs()).unwrap_or(0);
                ui.label(RichText::new(crate::trf!("läuft … {secs} s", "running … {secs} s")).color(theme::p().muted));
            }
        });
            ui.add_space(6.0);
            let Some(report) = &app.diag_report else {
                hint(ui, crate::tr!("Noch kein Ergebnis.", "No result yet."));
                return;
            };
            egui::ScrollArea::vertical()
                .id_salt("diag-results")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for c in &report.checks {
                        ui.horizontal_top(|ui| {
                            widgets::dot(ui, level_color(c.level), true)
                                .on_hover_text(level_label(c.level));
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(&c.title).color(level_color(c.level)).strong(),
                                );
                                if !c.detail.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&c.detail)
                                                .monospace()
                                                .small()
                                                .color(theme::p().muted),
                                        )
                                        .selectable(true),
                                    );
                                }
                            });
                        });
                        ui.add_space(4.0);
                    }
                });
        },
    );
}

fn parse_whitelist(text: &str) -> Result<Vec<IpNet>, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            l.parse::<IpNet>()
                .or_else(|_| l.parse::<std::net::IpAddr>().map(IpNet::from))
                .map_err(|_| crate::trf!("ungültig: {l}", "invalid: {l}"))
        })
        .collect()
}

fn security(app: &mut GuiApp, ui: &mut Ui) {
    // Puffer bei Profilwechsel neu befüllen.
    if app.whitelist_profile != app.selected {
        app.whitelist_profile = app.selected.clone();
        app.whitelist_buf = app
            .profile()
            .security
            .allowed_clients
            .iter()
            .map(|n| format!("{n}\n"))
            .collect::<String>();
    }
    let mut buf = std::mem::take(&mut app.whitelist_buf);
    section(
        ui,
        crate::tr!(
            "Client-Filter / Subnetz-Lock",
            "Client filter / subnet lock"
        ),
        |ui| {
            hint(
                ui,
                crate::tr!(
                    "Eine IP oder ein CIDR-Netz pro Zeile (z. B. 192.168.10.0/24). Leer = alle Clients erlaubt. Gilt für TFTP, HTTP und Syslog (DHCP-Clients haben beim Booten noch keine IP).",
                    "One IP or CIDR network per line (e.g. 192.168.10.0/24). Empty = all clients allowed. Applies to TFTP, HTTP and Syslog (DHCP clients have no IP yet while booting)."
                ),
            );
            let resp = ui
                .add(
                    egui::TextEdit::multiline(&mut buf)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(6)
                        .desired_width(f32::INFINITY)
                        .hint_text("192.168.10.0/24\n10.0.0.5"),
                )
                .accessible_name(crate::tr!(
                    "Client-Filter: erlaubte IPs und Netze",
                    "Client filter: allowed IPs and networks"
                ));
            match parse_whitelist(&buf) {
                Ok(list) => {
                    if resp.changed() {
                        app.profile_mut().security.allowed_clients = list.clone();
                    }
                    if list.is_empty() {
                        ui.label(
                            RichText::new(crate::tr!(
                                "Keine Einschränkung aktiv",
                                "No restriction active"
                            ))
                            .color(theme::p().yellow),
                        );
                    } else {
                        ui.label(
                            RichText::new(crate::trf!(
                                "{} Einträge – nur diese Clients werden bedient",
                                "{} entries – only these clients are served",
                                list.len()
                            ))
                            .color(theme::p().green),
                        );
                    }
                }
                Err(e) => {
                    ui.label(
                        RichText::new(crate::trf!(
                            "{e} – Änderung nicht übernommen",
                            "{e} – change not applied"
                        ))
                        .color(theme::p().red),
                    );
                }
            }
        },
    );
    app.whitelist_buf = buf;
    ui.add_space(8.0);

    let minutes = app.profile().auto_shutdown_minutes;
    section(
        ui,
        crate::tr!("Sicherheits-Leitplanken", "Safeguards"),
        |ui| {
            let row = |ui: &mut Ui, ok: bool, text: String| {
                ui.horizontal(|ui| {
                    widgets::dot(
                        ui,
                        if ok {
                            theme::p().green
                        } else {
                            theme::p().yellow
                        },
                        true,
                    );
                    ui.label(text);
                });
            };
            let p = app.profile();
            row(
                ui,
                minutes > 0,
                if minutes > 0 {
                    crate::trf!(
                        "Auto-Shutdown nach {minutes} Minuten",
                        "Auto-shutdown after {minutes} minutes"
                    )
                } else {
                    crate::tr!(
                        "Auto-Shutdown aus (oben unter „Auto-Stopp“ setzen)",
                        "Auto-shutdown off (set “Auto-stop” above)"
                    )
                    .into()
                },
            );
            row(
                ui,
                !p.tftp.allow_write,
                if p.tftp.allow_write {
                    crate::tr!(
                        "TFTP-Upload erlaubt (nur ins Upload-Jail)",
                        "TFTP upload allowed (only into the upload jail)"
                    )
                    .into()
                } else {
                    "TFTP read-only".into()
                },
            );
            row(
                ui,
                !p.http.allow_upload,
                if p.http.allow_upload {
                    crate::tr!(
                        "HTTP-Upload erlaubt (nur ins Upload-Jail)",
                        "HTTP upload allowed (only into the upload jail)"
                    )
                    .into()
                } else {
                    crate::tr!("HTTP-Upload deaktiviert", "HTTP upload disabled").into()
                },
            );
            row(
                ui,
                !p.allow_overwrite,
                if p.allow_overwrite {
                    crate::tr!(
                        "Uploads dürfen Dateien überschreiben",
                        "Uploads may overwrite files"
                    )
                    .into()
                } else {
                    crate::tr!(
                        "Kein Überschreiben vorhandener Uploads",
                        "Existing uploads are never overwritten"
                    )
                    .into()
                },
            );
            row(
                ui,
                !(p.dhcp.enabled && p.dhcp.mode == crate::config::DhcpMode::Full),
                if p.dhcp.enabled && p.dhcp.mode == crate::config::DhcpMode::Full {
                    crate::tr!(
                        "Voller DHCP-Server aktiv – nur in isolierten Netzen!",
                        "Full DHCP server active – isolated networks only!"
                    )
                    .into()
                } else {
                    crate::tr!(
                        "Kein eigener DHCP-Adresspool aktiv",
                        "No own DHCP address pool active"
                    )
                    .into()
                },
            );
            row(
                ui,
                !p.security.allowed_clients.is_empty(),
                if p.security.allowed_clients.is_empty() {
                    crate::tr!("Kein Client-Filter", "No client filter").into()
                } else {
                    crate::tr!("Client-Filter aktiv", "Client filter active").into()
                },
            );
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_parsing() {
        let ok = parse_whitelist("10.0.0.0/8\n# Kommentar\n\n192.168.1.5\n").unwrap();
        assert_eq!(ok.len(), 2);
        assert_eq!(ok[1].to_string(), "192.168.1.5/32");
        assert!(parse_whitelist("10.0.0.0/33").is_err());
    }
}
