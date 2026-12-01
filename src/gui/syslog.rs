//! Tab "Syslog": durchsuchbare Tabelle mit Severity-/Quell-Filter und Export.

use eframe::egui::{self, DragValue, RichText, Ui};
use egui_extras::{Column, TableBuilder};

use super::widgets::{self, fmt_time, hint, mono};
use super::{GuiApp, theme};
use crate::servers::syslog::{self, SeverityClass, SyslogMessage, facility_name};

fn class_index(c: SeverityClass) -> usize {
    match c {
        SeverityClass::Error => 0,
        SeverityClass::Warning => 1,
        SeverityClass::Info => 2,
    }
}

fn severity_color(c: SeverityClass) -> egui::Color32 {
    match c {
        SeverityClass::Error => theme::p().red,
        SeverityClass::Warning => theme::p().yellow,
        SeverityClass::Info => theme::p().text,
    }
}

pub fn show(app: &mut GuiApp, ui: &mut Ui) {
    {
        let p = &mut app.profile_mut().syslog;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(
                &mut p.enabled,
                crate::tr!("Syslog-Server aktiv", "Syslog server enabled"),
            );
            ui.label(crate::tr!("UDP-Port", "UDP port"));
            widgets::number(
                ui,
                crate::tr!("Syslog UDP-Port", "Syslog UDP port"),
                DragValue::new(&mut p.port).range(1..=65535),
            );
            if p.port == 514 && cfg!(unix) {
                hint(
                    ui,
                    crate::tr!(
                        "(Port < 1024 benötigt Root – alternativ 1514)",
                        "(port < 1024 requires root – use 1514 instead)"
                    ),
                );
            }
            ui.separator();
            ui.label(crate::tr!("Mitschnitt in Datei", "Record to file"));
            widgets::opt_path_field(
                ui,
                "syslog-file",
                crate::tr!("Mitschnitt in Datei", "Capture to file"),
                &mut p.save_file,
                220.0,
            );
        });
        if p.save_file.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::tr!("Neue Datei ab", "New file at"));
                widgets::number(
                    ui,
                    crate::tr!(
                        "Syslog-Datei rotieren ab MiB (0 = nie)",
                        "Rotate syslog file at MiB (0 = never)"
                    ),
                    DragValue::new(&mut p.rotate_mb)
                        .range(0..=1_048_576)
                        .suffix(" MiB"),
                );
                ui.label(crate::tr!("aufbewahrte alte Dateien", "old files kept"));
                widgets::number(
                    ui,
                    crate::tr!(
                        "Anzahl aufbewahrter alter Syslog-Dateien",
                        "Number of old syslog files kept"
                    ),
                    DragValue::new(&mut p.keep_files)
                        .range(0..=crate::config::MAX_SYSLOG_KEEP_FILES),
                );
                let text = match (p.rotate_mb, p.keep_files) {
                    (0, _) => crate::tr!(
                        "(nie rotieren – die Datei wächst unbegrenzt)",
                        "(never rotate – the file grows without limit)"
                    )
                    .to_string(),
                    (mb, 0) => crate::trf!(
                        "(ab {mb} MiB wird die Datei geleert – ältere Meldungen gehen verloren)",
                        "(at {mb} MiB the file is emptied – older messages are lost)"
                    ),
                    (mb, n) => crate::trf!(
                        "(.1 … .{n}, zusammen höchstens etwa {} MiB)",
                        "(.1 … .{n}, at most about {} MiB in total)",
                        mb.saturating_mul(u64::from(n) + 1)
                    ),
                };
                hint(ui, text);
            });
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(crate::tr!("Schweregrad", "Severity"));
        for (i, (label, class)) in [
            (crate::tr!("Fehler", "Error"), SeverityClass::Error),
            (crate::tr!("Warnung", "Warning"), SeverityClass::Warning),
            ("Info", SeverityClass::Info),
        ]
        .into_iter()
        .enumerate()
        {
            let on = app.syslog_show[i];
            let color = if on {
                severity_color(class)
            } else {
                theme::p().dim
            };
            if ui
                .selectable_label(on, RichText::new(label).color(color))
                .clicked()
            {
                app.syslog_show[i] = !on;
            }
        }
        ui.separator();
        ui.label(crate::tr!("Quelle", "Source"));
        ui.add(
            egui::TextEdit::singleline(&mut app.syslog_source)
                .hint_text("IP")
                .desired_width(110.0)
                .font(egui::TextStyle::Monospace),
        )
        .accessible_name(crate::tr!("Quelle (IP)", "Source (IP)"));
        ui.label(crate::tr!("Suche", "Search"));
        ui.add(
            egui::TextEdit::singleline(&mut app.syslog_search)
                .hint_text(crate::tr!("Volltext", "Full text"))
                .desired_width(200.0),
        )
        .accessible_name(crate::tr!(
            "Suche in Syslog-Meldungen",
            "Search syslog messages"
        ));
        ui.checkbox(&mut app.syslog_follow, crate::tr!("Mitlaufen", "Follow"));
        if ui.button(crate::tr!("Leeren", "Clear")).clicked() {
            app.syslog.clear();
            app.sup.state.syslog.clear();
        }
        if ui.button(crate::tr!("Exportieren…", "Export…")).clicked() {
            export(app);
        }
    });

    let needle = app.syslog_search.to_lowercase();
    let source = app.syslog_source.trim().to_string();
    let rows: Vec<&SyslogMessage> = app
        .syslog
        .iter()
        .filter(|m| app.syslog_show[class_index(m.parsed.severity.class())])
        .filter(|m| source.is_empty() || m.source.to_string().contains(&source))
        .filter(|m| {
            needle.is_empty()
                || m.parsed.message.to_lowercase().contains(&needle)
                || m.parsed
                    .hostname
                    .as_deref()
                    .is_some_and(|h| h.to_lowercase().contains(&needle))
                || m.parsed
                    .app
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(&needle))
        })
        .collect();
    ui.label(
        RichText::new(crate::trf!(
            "{} von {} Meldungen",
            "{} of {} messages",
            rows.len(),
            app.syslog.len()
        ))
        .small()
        .color(theme::p().muted),
    );
    if app.syslog.is_empty() {
        hint(
            ui,
            crate::tr!(
                "Noch keine Syslog-Meldungen empfangen.",
                "No syslog messages received yet."
            ),
        );
        return;
    }

    TableBuilder::new(ui)
        .id_salt("syslog-table")
        .striped(true)
        .resizable(true)
        .stick_to_bottom(app.syslog_follow)
        .auto_shrink([false, false])
        .column(Column::exact(68.0))
        .column(Column::exact(110.0))
        .column(Column::exact(70.0))
        .column(Column::exact(92.0))
        .column(Column::initial(120.0).clip(true))
        .column(Column::initial(160.0).clip(true))
        .column(Column::remainder().clip(true))
        .header(22.0, |mut h| {
            for t in [
                crate::tr!("Zeit", "Time"),
                crate::tr!("Quelle", "Source"),
                "Facility",
                crate::tr!("Schweregrad", "Severity"),
                "Host",
                "App",
                crate::tr!("Meldung", "Message"),
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(t).strong().color(theme::p().muted));
                });
            }
        })
        .body(|body| {
            body.rows(20.0, rows.len(), |mut row| {
                let m = rows[row.index()];
                let p = &m.parsed;
                let color = severity_color(p.severity.class());
                row.col(|ui| {
                    ui.label(mono(fmt_time(m.received)).color(theme::p().muted))
                        .on_hover_text(p.timestamp.as_deref().unwrap_or(crate::tr!(
                            "kein Absender-Zeitstempel",
                            "no sender timestamp"
                        )));
                });
                row.col(|ui| {
                    ui.label(mono(m.source.to_string()));
                });
                row.col(|ui| {
                    ui.label(mono(facility_name(p.facility)).color(theme::p().muted));
                });
                row.col(|ui| {
                    ui.label(mono(p.severity.label()).color(color));
                });
                row.col(|ui| {
                    ui.label(mono(p.hostname.as_deref().unwrap_or("–")));
                });
                row.col(|ui| {
                    ui.label(mono(p.app.as_deref().unwrap_or("–")));
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(mono(&p.message).color(color)).truncate())
                        .on_hover_text(&p.message);
                });
            });
        });
}

fn export(app: &mut GuiApp) {
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(format!(
            "syslog-{}.txt",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ))
        .add_filter("Text", &["txt", "log"])
        .save_file()
    else {
        return;
    };
    match syslog::export(&app.syslog, &path) {
        Ok(()) => app.set_status(
            crate::trf!(
                "{} Syslog-Meldungen exportiert: {}",
                "{} syslog messages exported: {}",
                app.syslog.len(),
                path.display()
            ),
            false,
        ),
        Err(e) => app.set_status(
            crate::trf!("Export fehlgeschlagen: {e}", "Export failed: {e}"),
            true,
        ),
    }
}
