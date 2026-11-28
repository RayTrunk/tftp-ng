//! Tab "Dashboard / Live-Log": farbcodiertes Echtzeit-Log aller Dienste.

use std::io::Write;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, FontId, RichText, Ui};

use super::widgets::{fmt_time, hint};
use super::{GuiApp, theme};
use crate::servers::ServiceKind;
use crate::shutdown::format_remaining;

pub fn show(app: &mut GuiApp, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Filter");
        for kind in ServiceKind::ALL {
            let on = !app.log_hidden.contains(&kind);
            let color = if on {
                theme::service_color(kind)
            } else {
                theme::DIM
            };
            if ui
                .selectable_label(on, RichText::new(kind.label()).monospace().color(color))
                .clicked()
            {
                if on {
                    app.log_hidden.insert(kind);
                } else {
                    app.log_hidden.remove(&kind);
                }
            }
        }
        ui.separator();
        ui.label("Suche");
        ui.add(
            egui::TextEdit::singleline(&mut app.log_search)
                .hint_text("Volltext")
                .desired_width(200.0),
        );
        ui.checkbox(&mut app.log_follow, "Mitlaufen");
        if ui.button("Leeren").clicked() {
            app.logs.clear();
            app.sup.logs.clear();
        }
        if ui.button("Exportieren…").clicked() {
            export(app);
        }
    });

    // Kennzahlen
    ui.horizontal(|ui| {
        let stat = |ui: &mut Ui, label: &str, value: String| {
            ui.label(RichText::new(label).color(theme::MUTED));
            ui.label(RichText::new(value).monospace().strong());
            ui.add_space(14.0);
        };
        stat(
            ui,
            "Aktive Transfers",
            app.sup.state.transfers.active_count().to_string(),
        );
        stat(
            ui,
            "DHCP/PXE-Clients",
            app.sup.state.clients.snapshot().len().to_string(),
        );
        stat(
            ui,
            "Syslog-Meldungen",
            app.sup.state.syslog.len().to_string(),
        );
        stat(ui, "Log-Einträge", app.logs.len().to_string());
        stat(
            ui,
            "Auto-Stopp",
            app.sup
                .remaining()
                .map(format_remaining)
                .unwrap_or_else(|| {
                    if app.sup.is_running() {
                        "aus".into()
                    } else {
                        "–".into()
                    }
                }),
        );
    });
    ui.add_space(4.0);

    let needle = app.log_search.to_lowercase();
    let rows: Vec<usize> = app
        .logs
        .iter()
        .enumerate()
        .filter(|(_, e)| !app.log_hidden.contains(&e.service))
        .filter(|(_, e)| needle.is_empty() || e.message.to_lowercase().contains(&needle))
        .map(|(i, _)| i)
        .collect();

    if app.logs.is_empty() {
        hint(
            ui,
            "Noch keine Meldungen. Dienste über „Dienste starten“ aktivieren.",
        );
    }

    let font = FontId::monospace(12.5);
    let row_h = ui.fonts_mut(|f| f.row_height(&font));
    egui::Frame::new()
        .fill(theme::BG_DEEP)
        .corner_radius(4)
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("live-log")
                .auto_shrink([false, false])
                .stick_to_bottom(app.log_follow)
                .show_rows(ui, row_h, rows.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for &i in &rows[range] {
                        let e = &app.logs[i];
                        let mut job = LayoutJob::default();
                        let fmt = |color| TextFormat {
                            font_id: font.clone(),
                            color,
                            ..Default::default()
                        };
                        job.append(&fmt_time(e.time), 0.0, fmt(theme::DIM));
                        job.append(
                            &format!(" {:<5} ", e.level),
                            0.0,
                            fmt(theme::level_color(e.level)),
                        );
                        job.append(
                            &format!("{:<8} ", e.service.label()),
                            0.0,
                            fmt(theme::service_color(e.service)),
                        );
                        job.append(&e.message, 0.0, fmt(theme::level_color(e.level)));
                        let resp = ui.add(egui::Label::new(job).truncate());
                        if e.message.len() > 120 {
                            resp.on_hover_text(&e.message);
                        }
                    }
                });
        });
}

fn export(app: &mut GuiApp) {
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(format!(
            "tftp-ng-{}.log",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ))
        .add_filter("Logdatei", &["log", "txt"])
        .save_file()
    else {
        return;
    };
    let result = (|| -> std::io::Result<()> {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&path)?);
        for e in &app.logs {
            writeln!(
                f,
                "{} {:<5} {:<8} {}",
                super::widgets::fmt_datetime(e.time),
                e.level,
                e.service.label(),
                e.message
            )?;
        }
        f.flush()
    })();
    match result {
        Ok(()) => app.set_status(format!("Log exportiert: {}", path.display()), false),
        Err(e) => app.set_status(format!("Export fehlgeschlagen: {e}"), true),
    }
}
