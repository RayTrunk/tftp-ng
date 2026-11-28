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
            });
        });
    ui.add_space(6.0);
    clients(app, ui);
}

fn network_section(app: &mut GuiApp, ui: &mut Ui) {
    if app.dhcp_fallback {
        ui.label(
            RichText::new("Läuft gerade als ProxyDHCP: Beim Start hat ein fremder DHCP-Server geantwortet, deshalb vergibt tftp-NG keine Adressen.")
                .color(theme::YELLOW),
        );
        ui.add_space(4.0);
    }
    let server_ip = effective_server_ip(app.profile());
    let p = app.profile_mut();
    let d = &mut p.dhcp;
    section(ui, "DHCP-Server", |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(&mut d.enabled, "Aktiv");
            ui.separator();
            ui.radio_value(&mut d.mode, DhcpMode::Proxy, "ProxyDHCP (nur PXE)");
            ui.radio_value(&mut d.mode, DhcpMode::Full, "Standard-DHCP");
        });
        match d.mode {
            DhcpMode::Proxy => hint(
                ui,
                "Beantwortet nur PXE-/HTTP-Boot-Anfragen (UDP 67 + 4011). Die IP-Vergabe bleibt beim vorhandenen DHCP-Server – sicher im Firmennetz.",
            ),
            DhcpMode::Full => {
                ui.label(
                    RichText::new("Achtung: Vergibt selbst IP-Adressen – nur in isolierten Netzen ohne anderen DHCP-Server verwenden!")
                        .color(theme::YELLOW),
                );
                ui.checkbox(
                    &mut d.rogue_guard,
                    "Schutz: bei fremdem DHCP-Server automatisch auf ProxyDHCP umschalten",
                )
                .on_hover_text("Vor dem Start wird 2 s lang nach anderen DHCP-Servern gesucht. Antwortet einer, vergibt tftp-NG keine Adressen, sondern liefert nur PXE-Bootinformationen. Scheitert die Suche, startet DHCP nicht.");
            }
        }
        ui.add_space(4.0);
        let full = d.mode == DhcpMode::Full;
        egui::Grid::new("dhcp-net")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.add_enabled_ui(full, |ui| ui.label("Pool-Start / Anzahl"));
                ui.add_enabled_ui(full, |ui| {
                    ui.horizontal(|ui| {
                        widgets::ip_field(ui, "pool-start", &mut d.pool_start);
                        ui.add(DragValue::new(&mut d.pool_size).range(1..=65000));
                        let end = u32::from(d.pool_start)
                            .saturating_add(u32::from(d.pool_size).saturating_sub(1));
                        ui.label(
                            mono(format!("bis {}", std::net::Ipv4Addr::from(end)))
                                .color(theme::MUTED),
                        );
                    });
                });
                ui.end_row();
                ui.add_enabled_ui(full, |ui| ui.label("Subnetzmaske"));
                ui.add_enabled_ui(full, |ui| widgets::ip_field(ui, "mask", &mut d.subnet_mask));
                ui.end_row();
                ui.add_enabled_ui(full, |ui| ui.label("Gateway"));
                ui.add_enabled_ui(full, |ui| widgets::opt_ip_field(ui, "gw", &mut d.gateway));
                ui.end_row();
                ui.add_enabled_ui(full, |ui| ui.label("DNS-Server"));
                ui.add_enabled_ui(full, |ui| widgets::ip_list_field(ui, "dns", &mut d.dns));
                ui.end_row();
                ui.add_enabled_ui(full, |ui| ui.label("Lease-Dauer"));
                ui.add_enabled_ui(full, |ui| {
                    ui.add(
                        DragValue::new(&mut d.lease_secs)
                            .range(60..=604_800)
                            .suffix(" s"),
                    )
                });
                ui.end_row();
                ui.label("Next-Server (Opt. 66)");
                ui.horizontal(|ui| {
                    widgets::opt_ip_field(ui, "next-server", &mut d.next_server);
                    hint(ui, format!("leer = {server_ip}"));
                });
                ui.end_row();
            });
    });
}

fn boot_section(app: &mut GuiApp, ui: &mut Ui) {
    let http = app.profile().http.enabled;
    let b = &mut app.profile_mut().dhcp.boot;
    section(ui, "Bootfiles (Option 67) nach Architektur", |ui| {
        egui::Grid::new("dhcp-boot")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                let row = |ui: &mut Ui, label: &str, tip: &str, v: &mut String| {
                    ui.label(label).on_hover_text(tip);
                    widgets::text_field(ui, v, 220.0);
                    ui.end_row();
                };
                row(
                    ui,
                    "Legacy BIOS (0x00)",
                    "Option 93 = 0x0000, z. B. undionly.kpxe / pxelinux.0",
                    &mut b.bios,
                );
                row(
                    ui,
                    "UEFI x64 (0x07/0x09)",
                    "EFI BC / EFI x86-64, z. B. ipxe.efi / bootx64.efi",
                    &mut b.uefi_x64,
                );
                row(
                    ui,
                    "UEFI ARM64 (0x0B)",
                    "z. B. bootaa64.efi",
                    &mut b.uefi_arm64,
                );
                row(
                    ui,
                    "iPXE-Chainload (Opt. 77)",
                    "Wird geliefert, wenn bereits iPXE anfragt – verhindert Boot-Schleifen",
                    &mut b.ipxe_script,
                );
                row(
                    ui,
                    "Fallback",
                    "Wenn Option 93 fehlt oder unbekannt ist",
                    &mut b.fallback,
                );
            });
        hint(
            ui,
            if http {
                "UEFI-HTTP-Boot-Clients (Arch 0x10/0x13, „HTTPClient“) bekommen automatisch eine http://-URL auf dieses Bootfile."
            } else {
                "Tipp: HTTP-Server aktivieren, um UEFI-HTTP-Boot-Clients per URL zu bedienen. Vollständige http://-URLs sind hier ebenfalls möglich."
            },
        );
    });
}

fn clients(app: &mut GuiApp, ui: &mut Ui) {
    let list = app.sup.state.clients.snapshot();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Leases & PXE-Clients")
                .strong()
                .size(14.5)
                .color(theme::ACCENT),
        );
        ui.label(RichText::new(format!("{} Clients", list.len())).color(theme::MUTED));
        if ui.small_button("Liste leeren").clicked() {
            app.sup.state.clients.clear();
        }
    });
    if list.is_empty() {
        hint(ui, "Noch keine DHCP-/PXE-Anfragen empfangen.");
        return;
    }
    TableBuilder::new(ui)
        .id_salt("dhcp-clients")
        .striped(true)
        .resizable(true)
        .auto_shrink([false, false])
        .column(Column::exact(130.0))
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
                "Architektur",
                "iPXE",
                "Bootfile",
                "Letzte",
                "Zeit",
                "Lease bis",
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(t).strong().color(theme::MUTED));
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
                        RichText::new("ja").color(theme::GREEN)
                    } else {
                        RichText::new("–").color(theme::DIM)
                    });
                });
                row.col(|ui| {
                    ui.label(mono(c.bootfile.as_deref().unwrap_or("–")).color(theme::ACCENT));
                });
                row.col(|ui| {
                    ui.label(mono(&c.last_message));
                });
                row.col(|ui| {
                    ui.label(mono(fmt_time(c.last_seen)).color(theme::MUTED));
                });
                row.col(|ui| {
                    ui.label(
                        mono(
                            c.lease_expires
                                .map(fmt_datetime)
                                .unwrap_or_else(|| "–".into()),
                        )
                        .color(theme::MUTED),
                    );
                });
            });
        });
}
