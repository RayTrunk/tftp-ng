//! Tab "TFTP & HTTP": Ports, Read-Only/Upload-Jail, windowsize, ISO-Mounts,
//! Template-Regeln und die Tabelle laufender/abgeschlossener Transfers.

use std::path::PathBuf;

use eframe::egui::{self, DragValue, RichText, Ui};
use egui_extras::{Column, TableBuilder};

use super::widgets::{self, fmt_time, hint, mono, section};
use super::{GuiApp, theme};
use crate::config::{MAX_BLKSIZE, MIN_BLKSIZE, TemplateRule};
use crate::servers::human_bytes;
use crate::state::Direction;

pub fn show(app: &mut GuiApp, ui: &mut Ui) {
    let settings_height = (ui.available_height() * 0.55).max(220.0);
    egui::ScrollArea::vertical()
        .id_salt("svc-settings")
        .max_height(settings_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.columns(2, |cols| {
                tftp_section(app, &mut cols[0]);
                cols[0].add_space(8.0);
                http_section(app, &mut cols[0]);
                iso_section(app, &mut cols[1]);
                cols[1].add_space(8.0);
                template_section(app, &mut cols[1]);
            });
        });
    ui.add_space(6.0);
    transfers(app, ui);
}

fn tftp_section(app: &mut GuiApp, ui: &mut Ui) {
    let base = app.base_dir();
    let p = app.profile_mut();
    section(ui, "TFTP-Server", |ui| {
        egui::Grid::new("tftp-grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Aktiv");
                ui.checkbox(&mut p.tftp.enabled, "");
                ui.end_row();
                ui.label("UDP-Port");
                ui.add(DragValue::new(&mut p.tftp.port).range(1..=65535));
                ui.end_row();
                ui.label("Schreiben (WRQ)");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut p.tftp.allow_write, "erlauben");
                    if p.tftp.allow_write {
                        ui.label(
                            RichText::new("Uploads nur ins Upload-Jail")
                                .small()
                                .color(theme::YELLOW),
                        );
                    } else {
                        ui.label(
                            RichText::new("Read-Only (sicherer Standard)")
                                .small()
                                .color(theme::GREEN),
                        );
                    }
                });
                ui.end_row();
                ui.label("max. blksize");
                ui.add(
                    DragValue::new(&mut p.tftp.max_blksize)
                        .range(MIN_BLKSIZE..=MAX_BLKSIZE)
                        .speed(8),
                );
                ui.end_row();
                ui.label("max. windowsize");
                ui.horizontal(|ui| {
                    ui.add(DragValue::new(&mut p.tftp.max_windowsize).range(1..=1024));
                    hint(ui, "RFC 7440 – 16 bis 64 für schnelle Boot-Images");
                });
                ui.end_row();
                ui.label("Timeout / Retries");
                ui.horizontal(|ui| {
                    ui.add(
                        DragValue::new(&mut p.tftp.timeout_secs)
                            .range(1..=255)
                            .suffix(" s"),
                    );
                    ui.add(
                        DragValue::new(&mut p.tftp.retries)
                            .range(0..=20)
                            .suffix("×"),
                    );
                });
                ui.end_row();
                ui.label("Upload-Verzeichnis");
                ui.horizontal(|ui| {
                    widgets::path_field(ui, "upload-dir", &mut p.upload_dir, 140.0);
                    ui.checkbox(&mut p.allow_overwrite, "überschreiben");
                });
                ui.end_row();
            });
        let jail = p.resolved_upload_dir(&base).display().to_string();
        ui.add(
            egui::Label::new(
                RichText::new(format!("Jail: {jail}"))
                    .small()
                    .color(theme::MUTED),
            )
            .truncate(),
        )
        .on_hover_text(jail);
    });
}

fn http_section(app: &mut GuiApp, ui: &mut Ui) {
    let p = app.profile_mut();
    section(ui, "HTTP-Server (UEFI-HTTP-Boot / Provisioning)", |ui| {
        egui::Grid::new("http-grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Aktiv");
                ui.checkbox(&mut p.http.enabled, "");
                ui.end_row();
                ui.label("TCP-Port");
                ui.add(DragValue::new(&mut p.http.port).range(1..=65535));
                ui.end_row();
                ui.label("Upload (PUT/POST)");
                ui.checkbox(&mut p.http.allow_upload, "erlauben (nur ins Upload-Jail)");
                ui.end_row();
                ui.label("Bootmenü");
                ui.checkbox(&mut p.http.boot_menu, "für Live-ISOs erzeugen")
                    .on_hover_text(format!(
                        "Fehlt {} im Root-Verzeichnis, wird ein iPXE-Menü für die eingebundenen                          Live-ISOs (Debian-Live-Aufbau) ausgeliefert. Eine eigene Datei hat Vorrang.",
                        p.dhcp.boot.ipxe_script
                    ));
                ui.end_row();
                ui.label("Eigenes Root");
                widgets::opt_path_field(ui, "http-root", &mut p.http.root_dir, 220.0);
                ui.end_row();
            });
        hint(
            ui,
            "Leer = gleiches Root wie TFTP. UEFI-HTTP-Clients (Option 60 „HTTPClient“) bekommen per DHCP eine URL.",
        );
    });
}

fn iso_section(app: &mut GuiApp, ui: &mut Ui) {
    let base = app.base_dir();
    let root = app.profile().resolved_root(&base);
    let mut new_iso = std::mem::take(&mut app.new_iso);
    let p = app.profile_mut();
    section(ui, "Virtuelle ISO-Mounts (read-only)", |ui| {
        let mut remove = None;
        for (i, iso) in p.iso_mounts.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("x").on_hover_text("Entfernen").clicked() {
                    remove = Some(i);
                }
                let name = iso
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                ui.label(mono(format!("/iso/{name}/")).color(theme::ACCENT));
                ui.label(mono(iso.display().to_string()).color(theme::MUTED));
            });
        }
        if let Some(i) = remove {
            p.iso_mounts.remove(i);
        }
        if p.iso_mounts.is_empty() {
            hint(ui, "Keine ISOs eingebunden.");
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut new_iso)
                    .hint_text("Pfad zur .iso")
                    .desired_width(220.0)
                    .font(egui::TextStyle::Monospace),
            );
            if ui.small_button("…").clicked()
                && let Some(f) = rfd::FileDialog::new()
                    .add_filter("ISO-Image", &["iso"])
                    .set_directory(&root)
                    .pick_file()
            {
                new_iso = f
                    .strip_prefix(&root)
                    .map(PathBuf::from)
                    .unwrap_or(f)
                    .display()
                    .to_string();
            }
            if ui
                .add_enabled(!new_iso.trim().is_empty(), egui::Button::new("Hinzufügen"))
                .clicked()
            {
                p.iso_mounts.push(PathBuf::from(new_iso.trim()));
                new_iso.clear();
            }
        });
        hint(
            ui,
            "Relative Pfade beziehen sich auf das Root-Verzeichnis. Inhalt per TFTP und HTTP unter /iso/<name>/.",
        );
    });
    app.new_iso = new_iso;
}

fn template_section(app: &mut GuiApp, ui: &mut Ui) {
    let (mut pat, mut tpl) = std::mem::take(&mut app.new_rule);
    let p = app.profile_mut();
    section(ui, "Template-Regeln (fehlende Gerätedateien)", |ui| {
        ui.checkbox(&mut p.templates.enabled, "Templates aktiv");
        let mut remove = None;
        ui.horizontal(|ui| {
            ui.add_sized(
                [140.0, 18.0],
                egui::Label::new(RichText::new("Muster").color(theme::MUTED)),
            );
            ui.label(RichText::new("Template-Datei (relativ zum Root)").color(theme::MUTED));
        });
        {
            for (i, rule) in p.templates.rules.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    widgets::text_field(ui, &mut rule.pattern, 140.0);
                    widgets::path_field(ui, ("tpl", i), &mut rule.template, 210.0);
                    if ui
                        .small_button("x")
                        .on_hover_text("Regel entfernen")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut pat)
                        .hint_text("sep*.cnf.xml")
                        .desired_width(140.0)
                        .font(egui::TextStyle::Monospace),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut tpl)
                        .hint_text("templates/default.xml")
                        .desired_width(210.0)
                        .font(egui::TextStyle::Monospace),
                );
                if ui
                    .add_enabled(
                        !pat.trim().is_empty() && !tpl.trim().is_empty(),
                        egui::Button::new("Hinzufügen"),
                    )
                    .clicked()
                {
                    p.templates.rules.push(TemplateRule {
                        pattern: pat.trim().into(),
                        template: PathBuf::from(tpl.trim()),
                    });
                    pat.clear();
                    tpl.clear();
                }
            });
        }
        if let Some(i) = remove {
            p.templates.rules.remove(i);
        }
        hint(
            ui,
            "Platzhalter: {{CLIENT_IP}} {{CLIENT_MAC}} {{CLIENT_MAC_RAW}} {{CLIENT_MAC_UPPER}} {{SERVER_IP}} {{TIMESTAMP}} {{DATE}} {{FILENAME}}",
        );
    });
    app.new_rule = (pat, tpl);
}

fn transfers(app: &mut GuiApp, ui: &mut Ui) {
    let list = app.sup.state.transfers.snapshot();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Transfers")
                .strong()
                .size(14.5)
                .color(theme::ACCENT),
        );
        ui.label(
            RichText::new(format!(
                "{} gesamt, {} aktiv",
                list.len(),
                list.iter().filter(|t| t.result.is_none()).count()
            ))
            .color(theme::MUTED),
        );
        if ui.small_button("Abgeschlossene entfernen").clicked() {
            app.sup.state.transfers.clear_finished();
        }
    });
    if list.is_empty() {
        hint(ui, "Noch keine Transfers.");
        return;
    }
    TableBuilder::new(ui)
        .id_salt("transfers")
        .striped(true)
        .resizable(true)
        .auto_shrink([false, false])
        .column(Column::exact(64.0))
        .column(Column::exact(48.0))
        .column(Column::exact(26.0))
        .column(Column::initial(150.0).at_least(90.0))
        .column(Column::initial(240.0).at_least(100.0).clip(true))
        .column(Column::exact(130.0))
        .column(Column::exact(90.0))
        .column(Column::exact(90.0))
        .column(Column::remainder().at_least(80.0).clip(true))
        .header(22.0, |mut h| {
            for t in [
                "Start",
                "Dienst",
                "",
                "Client",
                "Datei",
                "Fortschritt",
                "Übertragen",
                "Rate",
                "Status",
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(t).strong().color(theme::MUTED));
                });
            }
        })
        .body(|body| {
            body.rows(22.0, list.len(), |mut row| {
                let t = &list[row.index()];
                row.col(|ui| {
                    ui.label(mono(fmt_time(t.started_at)).color(theme::MUTED));
                });
                row.col(|ui| {
                    ui.label(mono(t.service.label()).color(theme::service_color(t.service)));
                });
                row.col(|ui| {
                    let (arrow, tip) = match t.direction {
                        Direction::Download => ("DL", "Download (Server an Client)"),
                        Direction::Upload => ("UL", "Upload (Client an Server)"),
                    };
                    ui.label(mono(arrow)).on_hover_text(tip);
                });
                row.col(|ui| {
                    ui.label(mono(t.peer.to_string()));
                });
                row.col(|ui| {
                    ui.label(mono(&t.file)).on_hover_text(&t.file);
                });
                row.col(|ui| match t.progress() {
                    Some(p) => {
                        ui.add(
                            egui::ProgressBar::new(p)
                                .desired_width(120.0)
                                .show_percentage(),
                        );
                    }
                    None => {
                        ui.label(mono("–").color(theme::DIM));
                    }
                });
                row.col(|ui| {
                    ui.label(mono(human_bytes(t.bytes)));
                });
                row.col(|ui| {
                    ui.label(mono(format!("{}/s", human_bytes(t.rate_bps as u64))));
                });
                row.col(|ui| match &t.result {
                    None => {
                        ui.label(RichText::new("läuft").color(theme::ACCENT));
                    }
                    Some(Ok(())) => {
                        ui.label(
                            RichText::new(format!("fertig ({:.1} s)", t.elapsed.as_secs_f64()))
                                .color(theme::GREEN),
                        );
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(theme::RED))
                            .on_hover_text(e);
                    }
                });
            });
        });
}
