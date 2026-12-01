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
            ui.label(RichText::new(title).strong().color(theme::p().strong));
            ui.add_space(4.0);
            add(ui)
        })
        .inner
}

pub fn hint(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).small().color(theme::p().muted));
}

pub fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text).monospace()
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
