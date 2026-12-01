//! Tab "DHCP / PXE": Modus, Pool, Option 66/67, Bootfiles je Architektur, Client-Tabelle.

use eframe::egui::{self, DragValue, RichText, Ui};
use egui_extras::{Column, TableBuilder};

use super::widgets::{self, fmt_datetime, fmt_time, hint, mono, section};
use super::{GuiApp, theme};
use crate::config::DhcpMode;
use crate::supervisor::effective_server_ip;

pub fn show(app: &mut GuiApp, ui: &mut Ui) {
    let settings_height = (ui.available_height() * 0.6).max(240.0);
    egui::ScrollArea::vertical()
        .id_salt("dhcp-settings")
        .max_height(settings_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.columns(2, |cols| {
                network_section(app, &mut cols[0]);
                boot_section(app, &mut cols[1]);
                cols[1].add_space(8.0);
                ipxe_section(app, &mut cols[1]);
            });
        });
    ui.add_space(6.0);
    clients(app, ui);
}

fn network_section(app: &mut GuiApp, ui: &mut Ui) {
    if app.dhcp_fallback {
        ui.label(
            RichText::new(crate::tr!("Läuft gerade als ProxyDHCP: Beim Start hat ein fremder DHCP-Server geantwortet, deshalb vergibt tftp-NG keine Adressen.", "Currently running as ProxyDHCP: a foreign DHCP server answered at startup, so tftp-NG does not hand out addresses."))
                .color(theme::p().yellow),
        );
        ui.add_space(4.0);
    }
    let server_ip = effective_server_ip(app.profile());
    let p = app.profile_mut();
    let d = &mut p.dhcp;
    section(ui, crate::tr!("DHCP-Server", "DHCP server"), |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(&mut d.enabled, crate::tr!("Aktiv", "Enabled"));
            ui.separator();
            ui.radio_value(
                &mut d.mode,
                DhcpMode::Proxy,
                crate::tr!("ProxyDHCP (nur PXE)", "ProxyDHCP (PXE only)"),
            );
            ui.radio_value(
                &mut d.mode,
                DhcpMode::Full,
                crate::tr!("Standard-DHCP", "Standard DHCP"),
            );
        });
        match d.mode {
            DhcpMode::Proxy => hint(
                ui,
                crate::tr!(
                    "Beantwortet nur PXE-/HTTP-Boot-Anfragen (UDP 67 + 4011). Die IP-Vergabe bleibt beim vorhandenen DHCP-Server – sicher im Firmennetz.",
                    "Answers only PXE/HTTP boot requests (UDP 67 + 4011). Address assignment stays with the existing DHCP server – safe on corporate networks."
                ),
            ),
            DhcpMode::Full => {
                ui.label(
                    RichText::new(crate::tr!("Achtung: Vergibt selbst IP-Adressen – nur in isolierten Netzen ohne anderen DHCP-Server verwenden!", "Caution: hands out IP addresses itself – use only on isolated networks without another DHCP server!"))
                        .color(theme::p().yellow),
                );
                ui.checkbox(
                    &mut d.rogue_guard,
                    crate::tr!("Schutz: bei fremdem DHCP-Server automatisch auf ProxyDHCP umschalten", "Safeguard: switch to ProxyDHCP automatically if a foreign DHCP server answers"),
                )
                .on_hover_text(crate::tr!("Vor dem Start wird 2 s lang nach anderen DHCP-Servern gesucht. Antwortet einer, vergibt tftp-NG keine Adressen, sondern liefert nur PXE-Bootinformationen. Scheitert die Suche, startet DHCP nicht.", "Before starting, tftp-NG looks for other DHCP servers for 2 s. If one answers, tftp-NG hands out no addresses and only provides PXE boot information. If the search fails, DHCP does not start."));
            }
        }
        ui.add_space(4.0);
        let full = d.mode == DhcpMode::Full;
        egui::Grid::new("dhcp-net")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.add_enabled_ui(full, |ui| {
                    ui.label(crate::tr!("Pool-Start / Anzahl", "Pool start / size"))
                });
                ui.add_enabled_ui(full, |ui| {
                    ui.horizontal(|ui| {
                        widgets::ip_field(
                            ui,
                            "pool-start",
                            crate::tr!("Pool-Start", "Pool start"),
                            &mut d.pool_start,
                        );
                        widgets::number(
                            ui,
                            crate::tr!("Pool-Anzahl", "Pool size"),
                            DragValue::new(&mut d.pool_size).range(1..=65000),
                        );
                        let end = u32::from(d.pool_start)
                            .saturating_add(u32::from(d.pool_size).saturating_sub(1));
                        ui.label(
                            mono(crate::trf!(
                                "bis {}",
                                "to {}",
                                std::net::Ipv4Addr::from(end)
                            ))
                            .color(theme::p().muted),
                        );
                    });
                });
                ui.end_row();
                ui.add_enabled_ui(full, |ui| {
                    ui.label(crate::tr!("Subnetzmaske", "Subnet mask"))
                });
                ui.add_enabled_ui(full, |ui| {
                    widgets::ip_field(
                        ui,
                        "mask",
                        crate::tr!("Subnetzmaske", "Subnet mask"),
                        &mut d.subnet_mask,
                    )
                });
                ui.end_row();
                ui.add_enabled_ui(full, |ui| ui.label("Gateway"));
                ui.add_enabled_ui(full, |ui| {
                    widgets::opt_ip_field(ui, "gw", "Gateway", &mut d.gateway)
                });
                ui.end_row();
                ui.add_enabled_ui(full, |ui| ui.label(crate::tr!("DNS-Server", "DNS servers")));
                ui.add_enabled_ui(full, |ui| {
                    widgets::ip_list_field(
                        ui,
                        "dns",
                        crate::tr!("DNS-Server", "DNS servers"),
                        &mut d.dns,
                    )
                });
                ui.end_row();
                ui.add_enabled_ui(full, |ui| ui.label(crate::tr!("Lease-Dauer", "Lease time")));
                ui.add_enabled_ui(full, |ui| {
                    widgets::number(
                        ui,
                        crate::tr!("Lease-Dauer in Sekunden", "Lease time in seconds"),
                        DragValue::new(&mut d.lease_secs)
                            .range(60..=604_800)
                            .suffix(" s"),
                    )
                });
                ui.end_row();
                ui.label(crate::tr!("Next-Server (Opt. 66)", "Next server (opt. 66)"));
                ui.horizontal(|ui| {
                    widgets::opt_ip_field(
                        ui,
                        "next-server",
                        crate::tr!("Next-Server (Option 66)", "Next server (option 66)"),
                        &mut d.next_server,
                    );
                    hint(ui, crate::trf!("leer = {server_ip}", "empty = {server_ip}"));
                });
                ui.end_row();
            });
    });
}

/// iPXE und wimboot von den offiziellen Quellen ins Root laden.
fn ipxe_section(app: &mut GuiApp, ui: &mut Ui) {
    let plan = crate::fetch::plan(&app.profile().dhcp.boot);
    let root = app.profile().resolved_root(&app.base_dir());
    section(
        ui,
        crate::tr!("iPXE und wimboot", "iPXE and wimboot"),
        |ui| {
            let missing: Vec<&str> = plan
                .iter()
                .filter(|d| !root.join(&d.name).is_file())
                .map(|d| d.name.as_str())
                .collect();
            let sources = plan
                .iter()
                .map(|d| format!("{}  ←  {}", d.name, d.source.describe()))
                .collect::<Vec<_>>()
                .join(
                    "
",
                );
            ui.horizontal(|ui| {
                let busy = app.download_rx.is_some();
                let label = crate::tr!("Herunterladen", "Download");
                let resp = ui
                    .add_enabled(!busy && !missing.is_empty(), egui::Button::new(label))
                    .on_hover_text(sources);
                if resp.clicked() {
                    app.start_ipxe_download(root.clone(), plan.clone());
                }
                if busy {
                    ui.spinner();
                }
            });
            if missing.is_empty() {
                hint(
                    ui,
                    crate::tr!(
                        "Alle Dateien liegen im Root. Vorhandene Dateien ersetzt tftp-NG nie; zum Aktualisieren erst löschen.",
                        "All files are in the root. tftp-NG never replaces existing files; delete one first to update it."
                    ),
                );
            } else {
                hint(
                    ui,
                    crate::trf!(
                        "Fehlt im Root: {}. Vorhandene Dateien bleiben unverändert.",
                        "Missing in the root: {}. Existing files stay untouched.",
                        missing.join(", ")
                    ),
                );
            }
            hint(
                ui,
                crate::tr!(
                    "Quelle: iPXE 2.0.0 und wimboot 2.9.0 von GitHub (GPL-2.0), nur mit passender SHA-256.",
                    "Source: iPXE 2.0.0 and wimboot 2.9.0 from GitHub (GPL-2.0), only with matching SHA-256."
                ),
            );
        },
    );
}

fn boot_section(app: &mut GuiApp, ui: &mut Ui) {
    let http = app.profile().http.enabled;
    let b = &mut app.profile_mut().dhcp.boot;
    section(
        ui,
        crate::tr!(
            "Bootfiles (Option 67) nach Architektur",
            "Boot files (option 67) by architecture"
        ),
        |ui| {
            egui::Grid::new("dhcp-boot")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    let row = |ui: &mut Ui, label: &str, tip: &str, v: &mut String| {
                        ui.label(label).on_hover_text(tip);
                        widgets::text_field(ui, label, v, 220.0);
                        ui.end_row();
                    };
                    row(
                        ui,
                        "Legacy BIOS (0x00)",
                        crate::tr!(
                            "Option 93 = 0x0000, z. B. undionly.kpxe / pxelinux.0",
                            "Option 93 = 0x0000, e.g. undionly.kpxe / pxelinux.0"
                        ),
                        &mut b.bios,
                    );
                    row(
                        ui,
                        "UEFI x64 (0x07/0x09)",
                        crate::tr!(
                            "EFI BC / EFI x86-64, z. B. ipxe.efi / bootx64.efi",
                            "EFI BC / EFI x86-64, e.g. ipxe.efi / bootx64.efi"
                        ),
                        &mut b.uefi_x64,
                    );
                    row(
                        ui,
                        "UEFI ARM64 (0x0B)",
                        crate::tr!("z. B. bootaa64.efi", "e.g. bootaa64.efi"),
                        &mut b.uefi_arm64,
                    );
                    row(
                        ui,
                        crate::tr!("iPXE-Chainload (Opt. 77)", "iPXE chainload (opt. 77)"),
                        crate::tr!(
                            "Wird geliefert, wenn bereits iPXE anfragt – verhindert Boot-Schleifen",
                            "Served when iPXE itself is asking – prevents boot loops"
                        ),
                        &mut b.ipxe_script,
                    );
                    row(
                        ui,
                        "Fallback",
                        crate::tr!(
                            "Wenn Option 93 fehlt oder unbekannt ist",
                            "When option 93 is missing or unknown"
                        ),
                        &mut b.fallback,
                    );
                });
            hint(
                ui,
                if http {
                    crate::tr!(
                        "UEFI-HTTP-Boot-Clients (Arch 0x10/0x13, „HTTPClient“) bekommen automatisch eine http://-URL auf dieses Bootfile.",
                        "UEFI HTTP boot clients (arch 0x10/0x13, “HTTPClient”) automatically get an http:// URL to this boot file."
                    )
                } else {
                    crate::tr!(
                        "Tipp: HTTP-Server aktivieren, um UEFI-HTTP-Boot-Clients per URL zu bedienen. Vollständige http://-URLs sind hier ebenfalls möglich.",
                        "Tip: enable the HTTP server to serve UEFI HTTP boot clients via URL. Full http:// URLs are also allowed here."
                    )
                },
            );
        },
    );
}

fn clients(app: &mut GuiApp, ui: &mut Ui) {
    let list = app.sup.state.clients.snapshot();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(crate::tr!("Leases & PXE-Clients", "Leases & PXE clients"))
                .strong()
                .color(theme::p().strong),
        );
        ui.label(
            RichText::new(crate::trf!("{} Clients", "{} clients", list.len()))
                .color(theme::p().muted),
        );
        if ui
            .small_button(crate::tr!("Liste leeren", "Clear list"))
            .clicked()
        {
            app.sup.state.clients.clear();
        }
    });
    if list.is_empty() {
        hint(
            ui,
            crate::tr!(
                "Noch keine DHCP-/PXE-Anfragen empfangen.",
                "No DHCP/PXE requests received yet."
            ),
        );
        return;
    }
    // Eine MAC-Adresse hat immer 17 Zeichen und soll nie abgeschnitten werden.
    let mac_width = widgets::mono_width(ui, 17);
    TableBuilder::new(ui)
        .id_salt("dhcp-clients")
        .striped(true)
        .resizable(true)
        .auto_shrink([false, false])
        .column(Column::exact(mac_width))
        .column(Column::exact(110.0))
        .column(Column::initial(120.0).clip(true))
        .column(Column::initial(130.0))
        .column(Column::exact(44.0))
        .column(Column::initial(180.0).clip(true))
        .column(Column::exact(80.0))
        .column(Column::exact(70.0))
        .column(Column::remainder().at_least(120.0))
        .header(22.0, |mut h| {
            for t in [
                "MAC",
                "IP",
                "Hostname",
                crate::tr!("Architektur", "Architecture"),
                "iPXE",
                crate::tr!("Bootfile", "Boot file"),
                crate::tr!("Letzte", "Last"),
                crate::tr!("Zeit", "Time"),
                crate::tr!("Lease bis", "Lease until"),
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(t).strong().color(theme::p().muted));
                });
            }
        })
        .body(|body| {
            body.rows(22.0, list.len(), |mut row| {
                let c = &list[row.index()];
                row.col(|ui| {
                    ui.label(mono(c.mac.to_string()));
                });
                row.col(|ui| {
                    let ip = c.ip.map(|i| i.to_string()).unwrap_or_else(|| {
                        if c.proxy {
                            "(Proxy)".into()
                        } else {
                            "–".into()
                        }
                    });
                    ui.label(mono(ip));
                });
                row.col(|ui| {
                    ui.label(c.hostname.as_deref().unwrap_or("–"));
                });
                row.col(|ui| {
                    let label = ui.label(c.arch.as_deref().unwrap_or("–"));
                    if let Some(v) = &c.vendor_class {
                        label.on_hover_text(v);
                    }
                });
                row.col(|ui| {
                    ui.label(if c.ipxe {
                        RichText::new(crate::tr!("ja", "yes")).color(theme::p().green)
                    } else {
                        RichText::new("–").color(theme::p().dim)
                    });
                });
                row.col(|ui| {
                    ui.label(mono(c.bootfile.as_deref().unwrap_or("–")));
                });
                row.col(|ui| {
                    ui.label(mono(&c.last_message));
                });
                row.col(|ui| {
                    ui.label(mono(fmt_time(c.last_seen)).color(theme::p().muted));
                });
                row.col(|ui| {
                    ui.label(
                        mono(
                            c.lease_expires
                                .map(fmt_datetime)
                                .unwrap_or_else(|| "–".into()),
                        )
                        .color(theme::p().muted),
                    );
                });
            });
        });
}
