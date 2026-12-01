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
    // Die Transfertabelle bekommt nur den Platz, den sie braucht; leer reicht eine Zeile.
    let reserve = if app.sup.state.transfers.snapshot().is_empty() {
        60.0
    } else {
        220.0
    };
    let settings_height = (ui.available_height() - reserve).max(220.0);
    egui::ScrollArea::vertical()
        .id_salt("svc-settings")
        .max_height(settings_height)
        .auto_shrink([false, true])
        // Sonst erscheint der Balken erst beim Überfahren, und abgeschnittene Einstellungen
        // (z. B. der HTTP-Server unter dem TFTP-Block) sehen wie das Ende der Seite aus.
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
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
    section(ui, crate::tr!("TFTP-Server", "TFTP server"), |ui| {
        egui::Grid::new("tftp-grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(crate::tr!("Aktiv", "Enabled"));
                ui.checkbox(&mut p.tftp.enabled, "")
                    .accessible_name(crate::tr!("TFTP-Server aktiv", "TFTP server enabled"));
                ui.end_row();
                ui.label(crate::tr!("UDP-Port", "UDP port"));
                widgets::number(
                    ui,
                    crate::tr!("TFTP UDP-Port", "TFTP UDP port"),
                    DragValue::new(&mut p.tftp.port).range(1..=65535),
                );
                ui.end_row();
                ui.label(crate::tr!("Schreiben (WRQ)", "Write (WRQ)"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut p.tftp.allow_write, crate::tr!("erlauben", "allow"));
                    if p.tftp.allow_write {
                        ui.label(
                            RichText::new(crate::tr!(
                                "Uploads nur ins Upload-Jail",
                                "Uploads only into the upload jail"
                            ))
                            .small()
                            .color(theme::p().yellow),
                        );
                    } else {
                        ui.label(
                            RichText::new(crate::tr!(
                                "Nur lesen (sicherer Standard)",
                                "Read-only (safe default)"
                            ))
                            .small()
                            .color(theme::p().green),
                        );
                    }
                });
                ui.end_row();
                ui.label("max. blksize");
                widgets::number(
                    ui,
                    "max. blksize",
                    DragValue::new(&mut p.tftp.max_blksize)
                        .range(MIN_BLKSIZE..=MAX_BLKSIZE)
                        .speed(8),
                );
                ui.end_row();
                ui.label("max. windowsize");
                ui.horizontal(|ui| {
                    widgets::number(
                        ui,
                        "max. windowsize",
                        DragValue::new(&mut p.tftp.max_windowsize).range(1..=1024),
                    );
                    hint(
                        ui,
                        crate::tr!(
                            "RFC 7440 – 16 bis 64 für schnelle Boot-Images",
                            "RFC 7440 – 16 to 64 for fast boot images"
                        ),
                    );
                });
                ui.end_row();
                ui.label("Timeout / Retries");
                ui.horizontal(|ui| {
                    widgets::number(
                        ui,
                        crate::tr!("Timeout in Sekunden", "Timeout in seconds"),
                        DragValue::new(&mut p.tftp.timeout_secs)
                            .range(1..=255)
                            .suffix(" s"),
                    );
                    widgets::number(
                        ui,
                        crate::tr!("Wiederholungen", "Retries"),
                        DragValue::new(&mut p.tftp.retries)
                            .range(0..=20)
                            .suffix("×"),
                    );
                });
                ui.end_row();
                ui.label(crate::tr!("Upload-Verzeichnis", "Upload directory"));
                ui.horizontal(|ui| {
                    widgets::path_field(
                        ui,
                        "upload-dir",
                        crate::tr!("Upload-Verzeichnis", "Upload directory"),
                        &mut p.upload_dir,
                        140.0,
                    );
                    ui.checkbox(
                        &mut p.allow_overwrite,
                        crate::tr!("überschreiben", "overwrite"),
                    );
                });
                ui.end_row();
            });
        let jail = p.resolved_upload_dir(&base).display().to_string();
        ui.add(
            egui::Label::new(
                RichText::new(format!("Jail: {jail}"))
                    .small()
                    .color(theme::p().muted),
            )
            .truncate(),
        )
        .on_hover_text(jail);
    });
}

fn http_section(app: &mut GuiApp, ui: &mut Ui) {
    let p = app.profile_mut();
    section(
        ui,
        crate::tr!(
            "HTTP-Server (UEFI-HTTP-Boot / Provisioning)",
            "HTTP server (UEFI HTTP boot / provisioning)"
        ),
        |ui| {
            egui::Grid::new("http-grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(crate::tr!("Aktiv", "Enabled"));
                ui.checkbox(&mut p.http.enabled, "")
                    .accessible_name(crate::tr!("HTTP-Server aktiv", "HTTP server enabled"));
                ui.end_row();
                ui.label(crate::tr!("TCP-Port", "TCP port"));
                widgets::number(ui, crate::tr!("HTTP-Port", "HTTP port"), DragValue::new(&mut p.http.port).range(1..=65535));
                ui.end_row();
                ui.label("Upload (PUT/POST)");
                ui.checkbox(&mut p.http.allow_upload, crate::tr!("erlauben (nur ins Upload-Jail)", "allow (only into the upload jail)"));
                ui.end_row();
                ui.label(crate::tr!("Bootmenü", "Boot menu"));
                ui.checkbox(&mut p.http.boot_menu, crate::tr!("für eingebundene ISOs erzeugen", "generate for mounted ISOs"))
                    .on_hover_text(crate::trf!(
                        "Fehlt {} im Root-Verzeichnis, wird ein iPXE-Menü für die eingebundenen ISOs ausgeliefert: Debian Live, Ubuntu, Arch, Fedora/RHEL und Windows (mit wimboot im Root). Eine eigene Datei hat Vorrang.", "If {} is missing from the root directory, an iPXE menu for the mounted ISOs is served: Debian Live, Ubuntu, Arch, Fedora/RHEL and Windows (with wimboot in the root). Your own file takes precedence.",
                        p.dhcp.boot.ipxe_script
                    ));
                ui.end_row();
                ui.label(crate::tr!("Windows-Freigabe", "Windows share"));
                ui.add(
                    egui::TextEdit::singleline(&mut p.http.windows_share)
                        .hint_text(r"\\server\win11")
                        .desired_width(220.0),
                )
                .accessible_name(crate::tr!("Windows-Freigabe", "Windows share"))
                .on_hover_text(crate::tr!(
                    "SMB-Freigabe mit dem entpackten Inhalt der Windows-ISO. Gesetzt: Der Windows-Eintrag im Bootmenü verbindet sich damit und startet setup.exe von dort. Leer: Windows PE startet, Setup findet aber keine Installationsdateien.",
                    "SMB share with the extracted contents of the Windows ISO. Set: the Windows entry in the boot menu connects to it and starts setup.exe from there. Empty: Windows PE starts, but setup finds no installation files."
                ));
                ui.end_row();
                ui.label(crate::tr!("Eigenes Root", "Custom root"));
                widgets::opt_path_field(
                    ui,
                    "http-root",
                    crate::tr!("Eigenes HTTP-Root", "Own HTTP root"),
                    &mut p.http.root_dir, 220.0);
                ui.end_row();
            });
            hint(
                ui,
                crate::tr!(
                    "Leer = gleiches Root wie TFTP. UEFI-HTTP-Clients (Option 60 „HTTPClient“) bekommen per DHCP eine URL.",
                    "Empty = same root as TFTP. UEFI HTTP clients (option 60 “HTTPClient”) receive a URL via DHCP."
                ),
            );
        },
    );
}

fn iso_section(app: &mut GuiApp, ui: &mut Ui) {
    let base = app.base_dir();
    let root = app.profile().resolved_root(&base);
    let mut new_iso = std::mem::take(&mut app.new_iso);
    let p = app.profile_mut();
    section(
        ui,
        crate::tr!(
            "Virtuelle ISO-Mounts (nur lesend)",
            "Virtual ISO mounts (read-only)"
        ),
        |ui| {
            let mut remove = None;
            for (i, iso) in p.iso_mounts.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui
                        .small_button("x")
                        .on_hover_text(crate::tr!("Entfernen", "Remove"))
                        .accessible_name(crate::tr!("ISO entfernen", "Remove ISO"))
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    let name = iso
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    ui.label(mono(format!("/iso/{name}/")).color(theme::p().accent));
                    let full = iso.display().to_string();
                    widgets::path_label(ui, mono(full.clone()).color(theme::p().muted), &full);
                });
            }
            if let Some(i) = remove {
                p.iso_mounts.remove(i);
            }
            if p.iso_mounts.is_empty() {
                hint(
                    ui,
                    crate::tr!("Keine ISOs eingebunden.", "No ISOs mounted."),
                );
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut new_iso)
                        .hint_text(crate::tr!("Pfad zur .iso", "Path to .iso"))
                        .desired_width(220.0)
                        .font(egui::TextStyle::Monospace),
                )
                .accessible_name(crate::tr!("Pfad zur .iso", "Path to .iso"));
                if ui
                    .button("…")
                    .on_hover_text(crate::tr!("ISO-Datei wählen", "Choose ISO file"))
                    .accessible_name(crate::tr!("ISO-Datei wählen", "Choose ISO file"))
                    .clicked()
                    && let Some(f) = rfd::FileDialog::new()
                        .add_filter(crate::tr!("ISO-Image", "ISO image"), &["iso"])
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
                    .add_enabled(
                        !new_iso.trim().is_empty(),
                        egui::Button::new(crate::tr!("Hinzufügen", "Add")),
                    )
                    .clicked()
                {
                    p.iso_mounts.push(PathBuf::from(new_iso.trim()));
                    new_iso.clear();
                }
            });
            hint(
                ui,
                crate::tr!(
                    "Relative Pfade beziehen sich auf das Root-Verzeichnis. Inhalt per TFTP und HTTP unter /iso/<name>/.",
                    "Relative paths refer to the root directory. Contents are served via TFTP and HTTP under /iso/<name>/."
                ),
            );
        },
    );
    app.new_iso = new_iso;
}

fn template_section(app: &mut GuiApp, ui: &mut Ui) {
    let (mut pat, mut tpl) = std::mem::take(&mut app.new_rule);
    let p = app.profile_mut();
    section(
        ui,
        crate::tr!(
            "Template-Regeln (fehlende Gerätedateien)",
            "Template rules (missing device files)"
        ),
        |ui| {
            ui.checkbox(
                &mut p.templates.enabled,
                crate::tr!("Templates aktiv", "Templates enabled"),
            );
            let mut remove = None;
            ui.horizontal(|ui| {
                ui.add_sized(
                    [140.0, 18.0],
                    egui::Label::new(
                        RichText::new(crate::tr!("Muster", "Pattern")).color(theme::p().muted),
                    ),
                );
                ui.label(
                    RichText::new(crate::tr!(
                        "Template-Datei (relativ zum Root)",
                        "Template file (relative to root)"
                    ))
                    .color(theme::p().muted),
                );
            });
            {
                for (i, rule) in p.templates.rules.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        widgets::text_field(
                            ui,
                            crate::tr!("Muster", "Pattern"),
                            &mut rule.pattern,
                            140.0,
                        );
                        widgets::path_field(
                            ui,
                            ("tpl", i),
                            crate::tr!("Template-Datei", "Template file"),
                            &mut rule.template,
                            210.0,
                        );
                        if ui
                            .small_button("x")
                            .on_hover_text(crate::tr!("Regel entfernen", "Remove rule"))
                            .accessible_name(crate::tr!("Regel entfernen", "Remove rule"))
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
                    )
                    .accessible_name(crate::tr!("Neues Muster", "New pattern"));
                    ui.add(
                        egui::TextEdit::singleline(&mut tpl)
                            .hint_text("templates/default.xml")
                            .desired_width(210.0)
                            .font(egui::TextStyle::Monospace),
                    )
                    .accessible_name(crate::tr!("Neue Template-Datei", "New template file"));
                    if ui
                        .add_enabled(
                            !pat.trim().is_empty() && !tpl.trim().is_empty(),
                            egui::Button::new(crate::tr!("Hinzufügen", "Add")),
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
                crate::tr!(
                    "Platzhalter: {{CLIENT_IP}} {{CLIENT_MAC}} {{CLIENT_MAC_RAW}} {{CLIENT_MAC_UPPER}} {{SERVER_IP}} {{TIMESTAMP}} {{DATE}} {{FILENAME}}",
                    "Placeholders: {{CLIENT_IP}} {{CLIENT_MAC}} {{CLIENT_MAC_RAW}} {{CLIENT_MAC_UPPER}} {{SERVER_IP}} {{TIMESTAMP}} {{DATE}} {{FILENAME}}"
                ),
            );
        },
    );
    app.new_rule = (pat, tpl);
}

fn transfers(app: &mut GuiApp, ui: &mut Ui) {
    let list = app.sup.state.transfers.snapshot();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Transfers").strong().color(theme::p().strong));
        ui.label(
            RichText::new(crate::trf!(
                "{} gesamt, {} aktiv",
                "{} total, {} active",
                list.len(),
                list.iter().filter(|t| t.result.is_none()).count()
            ))
            .color(theme::p().muted),
        );
        if ui
            .small_button(crate::tr!("Abgeschlossene entfernen", "Remove finished"))
            .clicked()
        {
            app.sup.state.transfers.clear_finished();
        }
    });
    if list.is_empty() {
        hint(ui, crate::tr!("Noch keine Transfers.", "No transfers yet."));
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
                crate::tr!("Dienst", "Service"),
                "",
                "Client",
                crate::tr!("Datei", "File"),
                crate::tr!("Fortschritt", "Progress"),
                crate::tr!("Übertragen", "Transferred"),
                "Rate",
                "Status",
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(t).strong().color(theme::p().muted));
                });
            }
        })
        .body(|body| {
            body.rows(22.0, list.len(), |mut row| {
                let t = &list[row.index()];
                row.col(|ui| {
                    ui.label(mono(fmt_time(t.started_at)).color(theme::p().muted));
                });
                row.col(|ui| {
                    ui.label(mono(t.service.label()).color(theme::service_color(t.service)));
                });
                row.col(|ui| {
                    let (arrow, tip) = match t.direction {
                        Direction::Download => (
                            "↓",
                            crate::tr!(
                                "Download (Server an Client)",
                                "Download (server to client)"
                            ),
                        ),
                        Direction::Upload => (
                            "↑",
                            crate::tr!("Upload (Client an Server)", "Upload (client to server)"),
                        ),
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
                        ui.label(mono("–").color(theme::p().dim));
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
                        ui.label(
                            RichText::new(crate::tr!("läuft", "running")).color(theme::p().accent),
                        );
                    }
                    Some(Ok(())) => {
                        ui.label(
                            RichText::new(crate::trf!(
                                "fertig ({:.1} s)",
                                "done ({:.1} s)",
                                t.elapsed.as_secs_f64()
                            ))
                            .color(theme::p().green),
                        );
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(theme::p().red))
                            .on_hover_text(e);
                    }
                });
            });
        });
}
