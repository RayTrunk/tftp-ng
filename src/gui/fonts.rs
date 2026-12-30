//! Schriftwahl: eine installierte Schrift für die Oberfläche und eine für Daten (Monospace)
//! statt der eingebauten. Zeichen, die der gewählten Schrift fehlen, ergänzen danach die
//! eingebauten Schriften und – über eframes Feature `system_fonts` – der Fallback des
//! Betriebssystems (z. B. für CJK).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, FontData, FontDefinitions, FontFamily, RichText, Ui};
use fontique::{
    Collection, CollectionOptions, FamilyInfo, FontInfo, FontStyle, FontWeight, FontWidth,
};

use super::theme;
use crate::tr;

/// Installierte Schriftfamilien, festbreite und proportionale getrennt, jeweils sortiert.
#[derive(Debug, Clone, Default)]
pub struct FontList {
    pub monospace: Vec<String>,
    pub proportional: Vec<String>,
}

impl FontList {
    pub fn contains(&self, name: &str) -> bool {
        self.monospace
            .iter()
            .chain(&self.proportional)
            .any(|n| n == name)
    }
}

fn system_collection() -> Collection {
    Collection::new(CollectionOptions {
        shared: false,
        system_fonts: true,
    })
}

/// Normaler Schnitt (Regular) einer Familie.
fn regular(family: &FamilyInfo) -> Option<&FontInfo> {
    family
        .match_font(
            FontWidth::NORMAL,
            FontStyle::Normal,
            FontWeight::NORMAL,
            false,
        )
        .or_else(|| family.default_font())
}

/// Festbreit, wenn schmale und breite Latin-Zeichen gleich weit vorrücken. Das Flag
/// `isFixedPitch` reicht nicht: CJK-Monospace-Schriften setzen es meist nicht, weil ihre
/// CJK-Zeichen doppelt so breit sind wie die lateinischen.
fn is_monospace(data: &[u8], index: u32) -> bool {
    use skrifa::MetadataProvider as _;
    let Ok(font) = skrifa::FontRef::from_index(data, index) else {
        return false;
    };
    let charmap = font.charmap();
    let metrics = font.glyph_metrics(
        skrifa::instance::Size::unscaled(),
        skrifa::instance::LocationRef::default(),
    );
    let mut widths = ['i', 'l', 'M', 'W', '0', '.']
        .into_iter()
        .map(|c| charmap.map(c).and_then(|g| metrics.advance_width(g)));
    let Some(Some(first)) = widths.next() else {
        return false;
    };
    first > 0.0 && widths.all(|w| w.is_some_and(|w| (w - first).abs() < 0.5))
}

/// Listet die installierten Schriftfamilien auf. Dauert je nach System einige hundert
/// Millisekunden, deshalb nur im Hintergrund aufrufen.
fn scan() -> FontList {
    let mut collection = system_collection();
    let names: Vec<String> = collection
        .family_names()
        // `@…` sind unter Windows die vertikalen Varianten von CJK-Schriften.
        .filter(|n| !n.is_empty() && !n.starts_with('@'))
        .map(str::to_owned)
        .collect();
    let mut list = FontList::default();
    // Familien sind oft auch unter lokalisierten Namen eingetragen („ＭＳ ゴシック“ für
    // „MS Gothic“): jede nur einmal, unter ihrem Hauptnamen.
    let mut seen = std::collections::HashSet::new();
    for name in names {
        let Some(family) = collection.family_by_name(&name) else {
            continue;
        };
        if !seen.insert(family.id()) {
            continue;
        }
        let name = family.name().to_owned();
        let mono = regular(&family)
            .and_then(|f| f.load(None).map(|b| is_monospace(b.as_ref(), f.index())))
            .unwrap_or(false);
        if mono {
            list.monospace.push(name);
        } else {
            list.proportional.push(name);
        }
    }
    for v in [&mut list.monospace, &mut list.proportional] {
        v.sort_by_key(|n| n.to_lowercase());
        v.dedup();
    }
    list
}

fn load(collection: &mut Collection, name: &str) -> Option<FontData> {
    let family = collection.family_by_name(name)?;
    let font = regular(&family)?;
    // Per Memory-Map, ohne die Datei zu kopieren.
    let (data, _) = font.load(None)?.into_raw_parts();
    Some(FontData::from_blob(data, font.index()))
}

/// Eingebaute Schriften, davor die gewählten.
fn definitions(ui_font: Option<&str>, mono_font: Option<&str>) -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    let mut collection = system_collection();
    for (name, family, key) in [
        (ui_font, FontFamily::Proportional, "user-ui"),
        (mono_font, FontFamily::Monospace, "user-mono"),
    ] {
        let Some(name) = name else {
            continue;
        };
        match load(&mut collection, name) {
            Some(data) => {
                defs.font_data.insert(key.to_owned(), Arc::new(data));
                defs.families
                    .entry(family)
                    .or_default()
                    .insert(0, key.to_owned());
                tracing::debug!(target: "core", "{}", crate::trf!(
                    "Schrift geladen: {name}",
                    "Font loaded: {name}"
                ));
            }
            None => tracing::warn!(target: "core", "{}", crate::trf!(
                "Schrift „{name}“ nicht gefunden – eingebaute Schrift wird verwendet",
                "Font \"{name}\" not found – using the built-in font"
            )),
        }
    }
    defs
}

/// Zählt Aufrufe von [`apply`], damit eine langsame ältere Ladung keine neuere überschreibt.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Setzt die Schriften. Das Laden läuft im Hintergrund; bis dahin bleibt die bisherige Schrift.
pub fn apply(ctx: &egui::Context, ui_font: Option<String>, mono_font: Option<String>) {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    if ui_font.is_none() && mono_font.is_none() {
        ctx.set_fonts(FontDefinitions::default());
        return;
    }
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let defs = definitions(ui_font.as_deref(), mono_font.as_deref());
        if GENERATION.load(Ordering::SeqCst) == generation {
            ctx.set_fonts(defs);
            ctx.request_repaint();
        }
    });
}

/// Liste der installierten Schriften, beim ersten Bedarf im Hintergrund erstellt.
#[derive(Default)]
pub struct FontCatalog {
    rx: Option<Receiver<FontList>>,
    list: Option<FontList>,
}

impl FontCatalog {
    /// `None`, solange die Liste noch erstellt wird.
    pub fn get(&mut self, ctx: &egui::Context) -> Option<&FontList> {
        if self.list.is_none() && self.rx.is_none() {
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(scan());
                ctx.request_repaint();
            });
            self.rx = Some(rx);
        }
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(list) => {
                    self.list = Some(list);
                    self.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.list = Some(FontList::default());
                    self.rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        self.list.as_ref()
    }
}

/// Auswahlfeld mit Suchfeld für eine Schriftfamilie; liefert `true` bei einer Änderung.
/// `monospace_first` sortiert die festbreiten Schriften nach oben.
pub fn picker(
    ui: &mut Ui,
    id: &str,
    name: &str,
    value: &mut Option<String>,
    catalog: &mut FontCatalog,
    monospace_first: bool,
) -> bool {
    let before = value.clone();
    let ctx = ui.ctx().clone();
    let builtin = tr!("Eingebaut (Standard)", "Built-in (default)");
    let selected = match (value.as_deref(), catalog.get(&ctx)) {
        (None, _) => builtin.to_owned(),
        (Some(v), Some(list)) if !list.contains(v) => {
            crate::trf!("{v} (nicht gefunden)", "{v} (not found)")
        }
        (Some(v), _) => v.to_owned(),
    };
    egui::ComboBox::from_id_salt(id)
        .width(220.0)
        .height(360.0)
        .selected_text(selected)
        // Sonst schlösse schon der Klick ins Suchfeld das Popup.
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            let filter_id = ui.make_persistent_id((id, "filter"));
            let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id)).unwrap_or_default();
            ui.add(
                egui::TextEdit::singleline(&mut filter)
                    .hint_text(tr!("Suchen …", "Search …"))
                    .desired_width(f32::INFINITY),
            )
            .accessible_name(crate::trf!("{name}: suchen", "{name}: search"));
            if ui.selectable_value(value, None, builtin).clicked() {
                ui.close();
            }
            match catalog.get(&ctx) {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr!("Schriften werden gesucht …", "Looking for fonts …"));
                    });
                }
                Some(list) => {
                    let needle = filter.to_lowercase();
                    let mono = (tr!("Festbreit", "Monospace"), &list.monospace);
                    let prop = (tr!("Proportional", "Proportional"), &list.proportional);
                    let groups = if monospace_first {
                        [mono, prop]
                    } else {
                        [prop, mono]
                    };
                    for (title, names) in groups {
                        let mut hits = names
                            .iter()
                            .filter(|n| needle.is_empty() || n.to_lowercase().contains(&needle))
                            .peekable();
                        if hits.peek().is_none() {
                            continue;
                        }
                        ui.separator();
                        ui.label(RichText::new(title).small().color(theme::p().muted));
                        for n in hits {
                            if ui
                                .selectable_value(value, Some(n.clone()), n.as_str())
                                .clicked()
                            {
                                ui.close();
                            }
                        }
                    }
                }
            }
            ui.data_mut(|d| d.insert_temp(filter_id, filter));
        })
        .response
        .accessible_name(name);
    *value != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_without_choice_are_the_builtin_ones() {
        assert_eq!(definitions(None, None), FontDefinitions::default());
    }

    #[test]
    fn unknown_font_falls_back_to_builtin() {
        let defs = definitions(None, Some("Keine-Schrift-dieses-Namens-1234"));
        assert_eq!(defs, FontDefinitions::default());
    }

    /// Hängt von den installierten Schriften ab: `cargo test scan_system_fonts -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn scan_system_fonts() {
        let t = std::time::Instant::now();
        let list = scan();
        println!(
            "{} festbreit, {} proportional in {:?}",
            list.monospace.len(),
            list.proportional.len(),
            t.elapsed()
        );
        println!("festbreit: {}", list.monospace.join(", "));
        assert!(!list.proportional.is_empty());
    }

    #[test]
    fn monospace_detection_on_builtin_fonts() {
        // Die eingebauten egui-Schriften: Hack ist festbreit, Ubuntu-Light nicht.
        let defs = FontDefinitions::default();
        let check = |key: &str| {
            let fd = &defs.font_data[key];
            is_monospace((*fd.font).as_ref(), fd.index)
        };
        assert!(check("Hack"));
        assert!(!check("Ubuntu-Light"));
    }
}
