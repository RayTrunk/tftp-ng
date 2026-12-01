//! Eingabefelder mit Validierung und kleine UI-Helfer.

use std::fmt::Debug;
use std::hash::Hash;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::SystemTime;

use eframe::egui::{self, RichText, TextEdit, TextStyle, Ui};

use super::theme;

/// Gezeichneter Status-Punkt (gefüllt oder Ring) – unabhängig von Symbolschriften.
pub fn dot(ui: &mut Ui, color: egui::Color32, filled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    let c = rect.center();
    if filled {
        ui.painter().circle_filled(c, 5.0, color);
    } else {
        ui.painter()
            .circle_stroke(c, 4.0, egui::Stroke::new(1.5, color));
    }
    resp
}

/// Art eines Zustandssymbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Ok,
    Info,
    Warn,
    Error,
}

/// Zustandssymbol, das sich auch ohne Farbsehen unterscheidet: Haken im Kreis (OK), „i“ im
/// Kreis (Info), Ausrufezeichen im Dreieck (Warnung), Kreuz im Kreis (Fehler).
pub fn mark(ui: &mut Ui, m: Mark) -> egui::Response {
    use egui::{Stroke, pos2, vec2};
    let (rect, resp) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
    let c = rect.center();
    let p = theme::p();
    // Fast schwarz statt Hintergrundfarbe: bleibt auf Gelb und Grün auch in hellen Designs lesbar.
    let ink = Stroke::new(1.6, egui::Color32::from_rgb(0x14, 0x15, 0x17));
    let painter = ui.painter();
    match m {
        Mark::Ok => {
            painter.circle_filled(c, 6.5, p.green);
            painter.line_segment([c + vec2(-3.2, 0.2), c + vec2(-1.0, 2.6)], ink);
            painter.line_segment([c + vec2(-1.0, 2.6), c + vec2(3.4, -2.4)], ink);
        }
        Mark::Info => {
            painter.circle_filled(c, 6.5, p.accent);
            painter.line_segment([c + vec2(0.0, -0.6), c + vec2(0.0, 3.4)], ink);
            painter.circle_filled(c + vec2(0.0, -3.0), 1.0, ink.color);
        }
        Mark::Warn => {
            let pts = vec![
                pos2(c.x, c.y - 6.5),
                pos2(c.x + 7.0, c.y + 5.5),
                pos2(c.x - 7.0, c.y + 5.5),
            ];
            painter.add(egui::Shape::convex_polygon(pts, p.yellow, Stroke::NONE));
            painter.line_segment([c + vec2(0.0, -2.6), c + vec2(0.0, 1.6)], ink);
            painter.circle_filled(c + vec2(0.0, 3.6), 0.9, ink.color);
        }
        Mark::Error => {
            painter.circle_filled(c, 6.5, p.red);
            painter.line_segment([c + vec2(-2.8, -2.8), c + vec2(2.8, 2.8)], ink);
            painter.line_segment([c + vec2(-2.8, 2.8), c + vec2(2.8, -2.8)], ink);
        }
    }
    resp
}

/// Textfeld für einen Wert, der aus Text geparst wird. Ungültige Eingaben werden rot
/// dargestellt und nicht übernommen; ohne Fokus zeigt das Feld immer den echten Wert.
pub fn parsed_field<T>(
    ui: &mut Ui,
    id_salt: impl Hash + Debug,
    name: &str,
    value: &mut T,
    width: f32,
    parse: impl Fn(&str) -> Option<T>,
    format: impl Fn(&T) -> String,
) -> bool {
    let id = ui.make_persistent_id(id_salt);
    let mut text = ui
        .data_mut(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| format(value));
    let valid = parse(&text).is_some();
    let mut edit = TextEdit::singleline(&mut text)
        .desired_width(width)
        .font(TextStyle::Monospace);
    if !valid {
        edit = edit.text_color(theme::p().red);
    }
    let resp = ui.add(edit).accessible_name(name);
    let mut changed = false;
    if resp.changed()
        && let Some(v) = parse(&text)
    {
        *value = v;
        changed = true;
    }
    if !resp.has_focus() {
        text = format(value);
    }
    ui.data_mut(|d| d.insert_temp(id, text));
    changed
}

pub fn ip_field(ui: &mut Ui, id: impl Hash + Debug, name: &str, v: &mut Ipv4Addr) -> bool {
    parsed_field(
        ui,
        id,
        name,
        v,
        120.0,
        |s| s.trim().parse().ok(),
        |v| v.to_string(),
    )
}

/// Leeres Feld = `None`.
pub fn opt_ip_field(
    ui: &mut Ui,
    id: impl Hash + Debug,
    name: &str,
    v: &mut Option<Ipv4Addr>,
) -> bool {
    parsed_field(
        ui,
        id,
        name,
        v,
        120.0,
        |s| {
            let s = s.trim();
            if s.is_empty() {
                Some(None)
            } else {
                s.parse().ok().map(Some)
            }
        },
        |v| v.map(|i| i.to_string()).unwrap_or_default(),
    )
}

/// Komma- oder leerzeichengetrennte IPv4-Liste.
pub fn ip_list_field(
    ui: &mut Ui,
    id: impl Hash + Debug,
    name: &str,
    v: &mut Vec<Ipv4Addr>,
) -> bool {
    parsed_field(
        ui,
        id,
        name,
        v,
        220.0,
        |s| {
            s.split([',', ' ', ';'])
                .filter(|p| !p.is_empty())
                .map(|p| p.parse().ok())
                .collect()
        },
        |v| {
            v.iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        },
    )
}

pub fn path_field(
    ui: &mut Ui,
    id: impl Hash + Debug,
    name: &str,
    v: &mut PathBuf,
    width: f32,
) -> bool {
    parsed_field(
        ui,
        id,
        name,
        v,
        width,
        |s| (!s.trim().is_empty()).then(|| PathBuf::from(s.trim())),
        |p| p.display().to_string(),
    )
}

pub fn opt_path_field(
    ui: &mut Ui,
    id: impl Hash + Debug,
    name: &str,
    v: &mut Option<PathBuf>,
    width: f32,
) -> bool {
    parsed_field(
        ui,
        id,
        name,
        v,
        width,
        |s| Some((!s.trim().is_empty()).then(|| PathBuf::from(s.trim()))),
        |p| {
            p.as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        },
    )
}

pub fn text_field(ui: &mut Ui, name: &str, v: &mut String, width: f32) -> bool {
    ui.add(
        TextEdit::singleline(v)
            .desired_width(width)
            .font(TextStyle::Monospace),
    )
    .accessible_name(name)
    .changed()
}

/// Gerahmter Abschnitt mit Überschrift.
pub fn section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, theme::p().border))
        .corner_radius(2)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Etwas größer als die Feldbeschriftungen, damit Abschnitte als Gliederung lesbar sind.
            let size = ui.style().text_styles[&TextStyle::Body].size + 2.0;
            ui.label(
                RichText::new(title)
                    .strong()
                    .size(size)
                    .color(theme::p().strong),
            );
            ui.add_space(6.0);
            add(ui)
        })
        .inner
}

pub fn hint(ui: &mut Ui, text: impl Into<String>) {
    // Eigenes, nicht ausgerichtetes Layout: In einem `cross_justify`-Layout setzt egui
    // umbrechenden Text sonst im Blocksatz, mit unruhig breiten Wortabständen.
    let text = RichText::new(text).small().color(theme::p().muted);
    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.label(text)
    });
}

pub fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text).monospace()
}

/// Breite einer Tabellenspalte für `chars` Zeichen Monospace-Text (inkl. Zellabstand), damit
/// feste Formate wie MAC-Adressen bei jedem Zoom vollständig hineinpassen.
pub fn mono_width(ui: &Ui, chars: usize) -> f32 {
    let font = TextStyle::Monospace.resolve(ui.style());
    let glyph = ui.ctx().fonts_mut(|f| f.glyph_width(&font, '0'));
    glyph * chars as f32 + 2.0 * ui.spacing().item_spacing.x + 4.0
}

/// Zahlenfeld (egui-`DragValue`), das wie ein Eingabefeld aussieht: dunkler Feldgrund und
/// Rahmen statt der Button-Fläche. Sonst ist nicht erkennbar, dass man hier tippen kann.
pub fn number(ui: &mut Ui, name: &str, value: egui::DragValue<'_>) -> egui::Response {
    ui.scope(|ui| {
        let c = theme::p();
        let w = &mut ui.visuals_mut().widgets;
        for v in [&mut w.inactive, &mut w.hovered] {
            v.weak_bg_fill = c.bg_deep;
            v.bg_fill = c.bg_deep;
        }
        w.inactive.bg_stroke = egui::Stroke::new(1.0, c.border);
        w.hovered.bg_stroke = egui::Stroke::new(1.0, c.accent);
        ui.add(value)
            .on_hover_text(crate::tr!(
                "Klicken und Wert eintippen – oder ziehen, um ihn zu ändern",
                "Click and type a value – or drag to change it"
            ))
            .accessible_name(name)
    })
    .inner
}

/// Pfad, der in einer Zeile höchstens den verbleibenden Platz belegt: zu lange Pfade werden
/// mit „…“ gekürzt, der volle Pfad steht im Tooltip.
pub fn path_label(ui: &mut Ui, text: RichText, full: &str) -> egui::Response {
    ui.add(egui::Label::new(text).truncate())
        .on_hover_text(full)
}

pub fn fmt_time(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t)
        .format("%H:%M:%S")
        .to_string()
}

pub fn fmt_datetime(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// Öffnet ein Verzeichnis im Dateimanager des Systems.
pub fn open_in_file_manager(path: &std::path::Path) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map(drop)
}
