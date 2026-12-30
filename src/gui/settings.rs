//! Tab "Einstellungen": Darstellung, Sprache, Konfigurationsdatei und Angaben zu Autor und Lizenz.

use eframe::egui::{self, RichText, Ui};

use super::{GuiApp, fonts, theme, widgets};
use crate::config::{ThemeId, ZOOM_RANGE};
use crate::i18n::Language;
use crate::tr;

const LICENSE_MIT_URL: &str = "https://github.com/RayTrunk/tftp-ng/blob/main/LICENSE-MIT";
const LICENSE_APACHE_URL: &str = "https://github.com/RayTrunk/tftp-ng/blob/main/LICENSE-APACHE";

pub fn show(app: &mut GuiApp, ui: &mut Ui) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.columns(2, |cols| {
            appearance(app, &mut cols[0]);
            cols[0].add_space(8.0);
            config_file(app, &mut cols[0]);
            about(app, &mut cols[1]);
        });
    });
}

fn appearance(app: &mut GuiApp, ui: &mut Ui) {
    widgets::section(
        ui,
        tr!("Darstellung & Sprache", "Appearance & language"),
        |ui| {
            let mut theme_id = app.config.ui.theme;
            let mut zoom = app.config.ui.zoom;
            let mut language = app.config.language;
            egui::Grid::new("settings-grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label(tr!("Design", "Theme"));
                    egui::ComboBox::from_id_salt("theme")
                        .width(200.0)
                        .selected_text(theme_id.label())
                        .show_ui(ui, |ui| {
                            for t in ThemeId::ALL {
                                ui.selectable_value(&mut theme_id, t, t.label());
                            }
                        })
                        .response
                        .accessible_name(tr!("Design", "Theme"));
                    ui.end_row();

                    ui.label(tr!("Zoom", "Zoom"));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Slider::new(&mut zoom, ZOOM_RANGE)
                                .step_by(0.05)
                                .custom_formatter(|v, _| format!("{:.0} %", v * 100.0))
                                .custom_parser(|s| {
                                    s.trim_end_matches('%')
                                        .trim()
                                        .parse::<f64>()
                                        .ok()
                                        .map(|v| v / 100.0)
                                }),
                        )
                        .accessible_name("Zoom");
                        if ui.small_button(tr!("Zurücksetzen", "Reset")).clicked() {
                            zoom = 1.0;
                        }
                    });
                    ui.end_row();

                    ui.label(tr!("Sprache", "Language"));
                    egui::ComboBox::from_id_salt("language")
                        .width(200.0)
                        .selected_text(language.label())
                        .show_ui(ui, |ui| {
                            for l in Language::ALL {
                                ui.selectable_value(&mut language, l, l.label());
                            }
                        })
                        .response
                        .accessible_name(tr!("Sprache", "Language"));
                    ui.end_row();

                    let mut font_changed = false;
                    ui.label(tr!("Schrift", "Font"));
                    font_changed |= fonts::picker(
                        ui,
                        "font-ui",
                        tr!("Schrift der Oberfläche", "Interface font"),
                        &mut app.config.ui.font,
                        &mut app.font_catalog,
                        false,
                    );
                    ui.end_row();

                    ui.label(tr!("Schrift für Daten", "Data font"));
                    font_changed |= fonts::picker(
                        ui,
                        "font-mono",
                        tr!(
                            "Schrift für Daten (Pfade, IPs, Logs)",
                            "Data font (paths, IPs, logs)"
                        ),
                        &mut app.config.ui.mono_font,
                        &mut app.font_catalog,
                        true,
                    );
                    ui.end_row();
                    if font_changed {
                        fonts::apply(
                            ui.ctx(),
                            app.config.ui.font.clone(),
                            app.config.ui.mono_font.clone(),
                        );
                    }
                });
            widgets::hint(
                ui,
                tr!(
                    "„Schrift für Daten“ gilt für Pfade, IPs, Logs und Syslog-Meldungen; festbreite Schriften stehen oben. Zeichen, die einer Schrift fehlen (z. B. Chinesisch, Japanisch, Koreanisch), ergänzt das System automatisch. Für exakt bündige CJK-Texte eine festbreite Schrift mit CJK-Zeichen wählen, etwa MS Gothic, Sarasa Mono oder Noto Sans Mono CJK.",
                    "“Data font” is used for paths, IPs, logs and syslog messages; monospace fonts are listed first. Characters a font lacks (e.g. Chinese, Japanese, Korean) are filled in by the system automatically. For exactly aligned CJK text, choose a monospace font with CJK glyphs, such as MS Gothic, Sarasa Mono or Noto Sans Mono CJK."
                ),
            );

            if theme_id != app.config.ui.theme || zoom != app.config.ui.zoom {
                app.config.ui.theme = theme_id;
                app.config.ui.zoom = zoom;
                theme::apply(ui.ctx(), theme_id, zoom);
            }
            if language != app.config.language {
                app.config.language = language;
                crate::i18n::set(language);
            }
            ui.add_space(4.0);
            widgets::hint(
                ui,
                tr!(
                    "Änderungen wirken sofort. „Speichern“ übernimmt sie dauerhaft in tftp-ng.toml.",
                    "Changes take effect immediately. \"Save\" stores them permanently in tftp-ng.toml."
                ),
            );
            // In den Spalten wären Knöpfe sonst so breit wie der Abschnitt.
            ui.horizontal(|ui| {
                let save = egui::Button::new(tr!("Speichern", "Save"));
                if ui.add_enabled(app.is_dirty(), save).clicked() {
                    app.save();
                }
            });
        },
    );
}

fn config_file(app: &mut GuiApp, ui: &mut Ui) {
    widgets::section(ui, tr!("Konfigurationsdatei", "Configuration file"), |ui| {
        ui.label(widgets::mono(app.config_path.display().to_string()));
        ui.horizontal(|ui| {
            if ui.button(tr!("Ordner öffnen", "Open folder")).clicked() {
                let dir = app.base_dir();
                if let Err(e) = widgets::open_in_file_manager(&dir) {
                    app.set_status(crate::trf!("Dateimanager: {e}", "File manager: {e}"), true);
                }
            }
        });
        widgets::hint(
            ui,
            tr!(
                "Relative Pfade in der Datei beziehen sich auf diesen Ordner.",
                "Relative paths in the file refer to this folder."
            ),
        );
    });
}

fn about(app: &GuiApp, ui: &mut Ui) {
    widgets::section(ui, tr!("Über tftp-NG", "About tftp-NG"), |ui| {
        ui.horizontal(|ui| {
            if let Some(tex) = &app.emblem {
                ui.add(egui::Image::new((tex.id(), egui::vec2(48.0, 48.0))));
            }
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(crate::DISPLAY_NAME)
                        .size(22.0)
                        .strong()
                        .color(theme::p().strong),
                );
                ui.label(crate::trf!("Version {}", "Version {}", crate::VERSION));
            });
        });
        ui.add_space(6.0);
        ui.label(tr!(
            "Portabler TFTP-, HTTP-, Syslog- und DHCP/PXE-Server – Nachfolger von tftpd64.",
            "Portable TFTP, HTTP, Syslog and DHCP/PXE server – a successor to tftpd64."
        ));
        ui.add_space(8.0);
        let muted = |t: &str| RichText::new(t).color(theme::p().muted);
        egui::Grid::new("about-grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(muted(tr!("Autor", "Author")));
                ui.label(crate::AUTHOR);
                ui.end_row();
                ui.label(muted("Copyright"));
                ui.label(crate::COPYRIGHT);
                ui.end_row();
                ui.label(muted(tr!("Lizenz", "License")));
                // Umbrechen statt die Spalte zu verbreitern – sonst ragt der Abschnitt bei
                // breiten Schriften (z. B. Monospace als Oberflächenschrift) aus dem Fenster.
                ui.add(
                    egui::Label::new(tr!(
                        "MIT oder Apache-2.0, nach Wahl des Nutzers",
                        "MIT or Apache-2.0, at your option"
                    ))
                    .wrap(),
                );
                ui.end_row();
                ui.label(muted(tr!("Projektseite", "Project page")));
                let page = crate::homepage();
                ui.hyperlink_to(page.trim_start_matches("https://"), page);
                ui.end_row();
                ui.label(muted(tr!("Quellcode", "Source code")));
                ui.hyperlink_to(
                    crate::REPOSITORY.trim_start_matches("https://"),
                    crate::REPOSITORY,
                );
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.hyperlink_to(tr!("Lizenztext MIT", "MIT license text"), LICENSE_MIT_URL);
            ui.label("·");
            ui.hyperlink_to(
                tr!("Lizenztext Apache-2.0", "Apache-2.0 license text"),
                LICENSE_APACHE_URL,
            );
        });
        ui.add_space(6.0);
        widgets::hint(
            ui,
            tr!(
                "Die Software wird ohne jede Gewährleistung bereitgestellt, so wie sie ist.",
                "The software is provided as is, without warranty of any kind."
            ),
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new(tr!(
                "Enthaltene Daten und Bibliotheken",
                "Included data and libraries"
            ))
            .strong(),
        );
        widgets::hint(
            ui,
            tr!(
                "Herstellerliste: IEEE-Registrierung (MA-L). Farbdesigns außer „tftp-NG“: aus Quillpad \
                 (R. Trunk). Bibliotheken wie egui, tokio, axum und clap stehen unter MIT- bzw. \
                 Apache-2.0-Lizenz; ihre Lizenzen gelten für den jeweiligen Code. Die Lizenztexte \
                 stehen in THIRD-PARTY-LICENSES.html im Download-Paket.",
                "Vendor list: IEEE registry (MA-L). Themes other than \"tftp-NG\": from Quillpad \
                 (R. Trunk). Libraries such as egui, tokio, axum and clap are MIT or Apache-2.0 \
                 licensed; their licenses apply to their code. The license texts are in \
                 THIRD-PARTY-LICENSES.html in the download package."
            ),
        );
    });
}
