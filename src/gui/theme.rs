//! Farbdesigns der GUI. `tftp-NG` ist das ursprüngliche dunkle Design in den Farben des Logos
//! (Tailwind "slate"); die übrigen übernehmen die Oberflächenfarben der Designs aus Quillpad.
//! Gezeichnet wird immer mit der Palette des aktiven Designs: `theme::p().muted` usw.

use std::sync::atomic::{AtomicUsize, Ordering};

use eframe::egui::{self, Color32, Stroke, Theme, ThemePreference, Vec2};

use crate::config::ThemeId;
use crate::servers::ServiceKind;

/// Farben eines Designs.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// Hintergrund von Eingabefeldern und Log-Ansicht.
    pub bg_deep: Color32,
    /// Kopf- und Statusleiste.
    pub bg_bar: Color32,
    /// Fläche der Seiten.
    pub bg: Color32,
    /// Zebrastreifen in Tabellen.
    pub stripe: Color32,
    /// Knöpfe, ausgewählter Tab.
    pub surface: Color32,
    pub surface_hover: Color32,
    pub border: Color32,
    pub text: Color32,
    /// Hervorgehobener Text (Logo, aktiver Tab).
    pub strong: Color32,
    pub muted: Color32,
    pub dim: Color32,
    pub accent: Color32,
    /// Auswahl und gedrückte Knöpfe.
    pub selection: Color32,
    pub green: Color32,
    /// Füllung des Start-Knopfs.
    pub green_fill: Color32,
    pub red: Color32,
    /// Füllung des Stopp-Knopfs.
    pub red_fill: Color32,
    pub yellow: Color32,
    pub violet: Color32,
    pub orange: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Mittelwert zweier Farben.
const fn mix(a: u32, b: u32) -> u32 {
    let r = (((a >> 16) & 0xff) + ((b >> 16) & 0xff)) / 2;
    let g = (((a >> 8) & 0xff) + ((b >> 8) & 0xff)) / 2;
    let bl = ((a & 0xff) + (b & 0xff)) / 2;
    (r << 16) | (g << 8) | bl
}

/// Palette aus den Quill-Farben: Fenster, Leiste, Text, gedämpfter Text, Knopf, Akzent, Linie,
/// Hover, Auswahl, Hintergrund des Schreibfelds; dazu die Statusfarben grün, rot, gelb, violett, orange.
const fn quill(dark: bool, ui: [u32; 10], status: [u32; 5]) -> Palette {
    let [
        window,
        menu,
        text,
        text_dim,
        button,
        accent,
        line,
        hover,
        selection,
        field,
    ] = ui;
    let [green, red, yellow, violet, orange] = status;
    Palette {
        dark,
        bg_deep: rgb(field),
        bg_bar: rgb(menu),
        bg: rgb(window),
        stripe: rgb(mix(window, field)),
        surface: rgb(button),
        surface_hover: rgb(hover),
        border: rgb(line),
        text: rgb(text),
        strong: rgb(text),
        muted: rgb(text_dim),
        dim: rgb(mix(text_dim, window)),
        accent: rgb(accent),
        selection: rgb(selection),
        green: rgb(green),
        green_fill: rgb(green),
        red: rgb(red),
        red_fill: rgb(red),
        yellow: rgb(yellow),
        violet: rgb(violet),
        orange: rgb(orange),
    }
}

/// Standarddesign: neutrales Graphit mit einer gedämpften Akzentfarbe.
const TFTP_NG: Palette = Palette {
    dark: true,
    bg_deep: rgb(0x18191b),
    bg_bar: rgb(0x2b2d30),
    bg: rgb(0x1f2023),
    stripe: rgb(0x25262a),
    surface: rgb(0x393b40),
    surface_hover: rgb(0x43454a),
    border: rgb(0x3e4045),
    text: rgb(0xd6d7da),
    strong: rgb(0xf0f1f2),
    muted: rgb(0x9a9ea6),
    dim: rgb(0x6c7078),
    accent: rgb(0x6b9bdc),
    selection: rgb(0x2e5c9a),
    green: rgb(0x75b37e),
    green_fill: rgb(0x3b7444),
    red: rgb(0xdf6b6b),
    red_fill: rgb(0x9e3838),
    yellow: rgb(0xd4a84a),
    violet: rgb(0xa98fcf),
    orange: rgb(0xd28c5a),
};

/// Reihenfolge wie [`ThemeId::ALL`].
static PALETTES: [Palette; 10] = [
    TFTP_NG,
    quill(
        false,
        [
            0xF3F3F3, 0xF7F7F7, 0x202020, 0x505050, 0xE2E2E2, 0x2F6FDB, 0xC4C4C4, 0xDCE8F8,
            0x8FB4EA, 0xFFFFFF,
        ],
        [0x2E7D32, 0xD12F2F, 0xAD6A00, 0x7A3FBF, 0xB35C00],
    ),
    quill(
        true,
        [
            0x2D2D30, 0x2D2D30, 0xE0E0E0, 0xA0A0A0, 0x3C3C40, 0x4C9AFF, 0x555558, 0x3E4A58,
            0x5080B0, 0x1F1F1F,
        ],
        [0x8FBC6F, 0xF08070, 0xE0D080, 0xC8A0F0, 0xE0A050],
    ),
    quill(
        false,
        [
            0xEEE8D5, 0xEEE8D5, 0x475B62, 0x576C74, 0xDDD6C1, 0x8C6A00, 0xC9C2AD, 0xE0DCC8,
            0xD9D2BC, 0xFDF6E3,
        ],
        [0x667500, 0xDC322F, 0x8C6A00, 0x6C71C4, 0xCB4B16],
    ),
    quill(
        true,
        [
            0x073642, 0x073642, 0xA8B5B5, 0x8B9B9D, 0x0A3F4C, 0xB58900, 0x1D4F5C, 0x0E4B5A,
            0x175A6B, 0x002B36,
        ],
        [0x859900, 0xEC5A55, 0xB58900, 0x8F94E6, 0xE46C34],
    ),
    quill(
        true,
        [
            0x3B4252, 0x3B4252, 0xECEFF4, 0xD8DEE9, 0x434C5E, 0x88C0D0, 0x4C566A, 0x4C566A,
            0x5E81AC, 0x2E3440,
        ],
        [0xA3BE8C, 0xE0848C, 0xEBCB8B, 0xB48EAD, 0xD08770],
    ),
    quill(
        true,
        [
            0x1E1F1C, 0x1E1F1C, 0xF8F8F2, 0xA0A090, 0x34352F, 0xF92672, 0x45463F, 0x3E3D32,
            0x49483E, 0x272822,
        ],
        [0xA6E22E, 0xF44747, 0xE6DB74, 0xAE81FF, 0xFD971F],
    ),
    quill(
        false,
        [
            0xE8DDC2, 0xEBE1C8, 0x433422, 0x6B5A40, 0xD6C8A6, 0x96601F, 0xBFAF8C, 0xDCCDA8,
            0xD8C9A3, 0xF4ECD8,
        ],
        [0x4F7A28, 0xB22222, 0x7A5C1E, 0x6B4C9A, 0xA0522D],
    ),
    quill(
        true,
        [
            0x000000, 0x000000, 0xFFFFFF, 0xFFFF00, 0x202020, 0x00FFFF, 0xFFFFFF, 0x0000C0,
            0x0000C0, 0x000000,
        ],
        [0x00FF00, 0xFF4040, 0xFFFF00, 0xFF80FF, 0xFFB000],
    ),
    // Klassisches Grau; Knöpfe heller als die Fläche, damit sie ohne 3D-Kanten erkennbar bleiben.
    quill(
        false,
        [
            0xC0C0C0, 0xC0C0C0, 0x000000, 0x404040, 0xDFDFDF, 0x000080, 0x808080, 0x000080,
            0xA6CAF0, 0xFFFFFF,
        ],
        [0x006000, 0xB00000, 0x5C5C00, 0x800080, 0x904000],
    ),
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

fn index(id: ThemeId) -> usize {
    ThemeId::ALL.iter().position(|t| *t == id).unwrap_or(0)
}

/// Palette des aktiven Designs.
pub fn p() -> &'static Palette {
    &PALETTES[CURRENT.load(Ordering::Relaxed)]
}

/// Gut lesbare Textfarbe auf einer Füllung: weiß, solange der Kontrast für großen,
/// fetten Text reicht (≥ 3:1), sonst fast schwarz.
pub fn on(fill: Color32) -> Color32 {
    const WHITE: Color32 = rgb(0xf8fafc);
    const BLACK: Color32 = rgb(0x111111);
    if contrast(WHITE, fill) >= 3.0 {
        WHITE
    } else {
        BLACK
    }
}

fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let s = f32::from(v) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// Kontrastverhältnis nach WCAG (1 bis 21).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `text`, wenn es sich von `fill` abhebt, sonst die passende Kontrastfarbe
/// (z. B. dunkelblaues Hover im Windows-98-Design).
fn readable(text: Color32, fill: Color32) -> Color32 {
    if contrast(text, fill) >= 4.5 {
        text
    } else {
        on(fill)
    }
}

/// Aktiviert Design und Zoomfaktor.
pub fn apply(ctx: &egui::Context, id: ThemeId, zoom: f32) {
    CURRENT.store(index(id), Ordering::Relaxed);
    let c = p();
    let mut v = if c.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = c.bg;
    v.window_fill = c.bg;
    v.extreme_bg_color = c.bg_deep;
    v.faint_bg_color = c.stripe;
    v.code_bg_color = c.bg_deep;
    v.override_text_color = Some(c.text);
    v.hyperlink_color = c.accent;
    v.window_stroke = Stroke::new(1.0, c.border);
    v.selection.bg_fill = c.selection;
    v.selection.stroke = Stroke::new(1.0, c.strong);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = c.bg;
    w.noninteractive.weak_bg_fill = c.bg;
    w.noninteractive.bg_stroke = Stroke::new(1.0, c.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, c.text);
    w.inactive.bg_fill = c.surface;
    w.inactive.weak_bg_fill = c.surface;
    w.inactive.bg_stroke = Stroke::new(1.0, c.border);
    w.inactive.fg_stroke = Stroke::new(1.0, c.text);
    w.hovered.bg_fill = c.surface_hover;
    w.hovered.weak_bg_fill = c.surface_hover;
    w.hovered.bg_stroke = Stroke::new(1.0, c.accent);
    w.hovered.fg_stroke = Stroke::new(1.5, readable(c.text, c.surface_hover));
    w.active.bg_fill = c.selection;
    w.active.weak_bg_fill = c.selection;
    w.active.bg_stroke = Stroke::new(1.0, c.accent);
    // egui nimmt diese Farbe auch für `.strong()`-Text auf der Fläche, deshalb immer `strong`;
    // die Auswahlfarben sind so gewählt, dass sie darauf lesbar bleibt.
    w.active.fg_stroke = Stroke::new(1.5, c.strong);
    w.open.bg_fill = c.surface_hover;
    w.open.weak_bg_fill = c.surface_hover;

    let (theme, pref) = if c.dark {
        (Theme::Dark, ThemePreference::Dark)
    } else {
        (Theme::Light, ThemePreference::Light)
    };
    ctx.set_visuals_of(theme, v);
    ctx.set_theme(pref);
    ctx.style_mut_of(theme, |s| {
        // Keine unnötigen Animationen.
        s.animation_time = 0.0;
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(8.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        // Feste Rollbalken statt eingeblendeter: man sieht, dass ein Bereich weitergeht.
        s.spacing.scroll = egui::style::ScrollStyle::solid();
        // Kleine Texte (Hinweise, Statusleiste) nur leicht unter Fließtextgröße: egui-Standard
        // sind 9 pt gegenüber 12.5 pt – zu klein zum Lesen.
        let body = s
            .text_styles
            .get(&egui::TextStyle::Body)
            .map_or(12.5, |f| f.size);
        if let Some(small) = s.text_styles.get_mut(&egui::TextStyle::Small) {
            small.size = body - 1.5;
        }
        let r = egui::CornerRadius::same(2);
        for w in [
            &mut s.visuals.widgets.noninteractive,
            &mut s.visuals.widgets.inactive,
            &mut s.visuals.widgets.hovered,
            &mut s.visuals.widgets.active,
            &mut s.visuals.widgets.open,
        ] {
            w.corner_radius = r;
        }
        s.visuals.menu_corner_radius = egui::CornerRadius::same(3);
        s.visuals.window_corner_radius = egui::CornerRadius::same(3);
    });
    ctx.set_zoom_factor(zoom);
}

pub fn level_color(level: tracing::Level) -> Color32 {
    let c = p();
    match level {
        tracing::Level::ERROR => c.red,
        tracing::Level::WARN => c.yellow,
        tracing::Level::INFO => c.text,
        tracing::Level::DEBUG => c.muted,
        tracing::Level::TRACE => c.dim,
    }
}

/// Dienstname für Kopfzeile und Filter, in normaler Schreibweise.
pub fn service_name(kind: ServiceKind) -> &'static str {
    match kind {
        ServiceKind::Core => crate::tr!("Programm", "App"),
        ServiceKind::Tftp => "TFTP",
        ServiceKind::Http => "HTTP",
        ServiceKind::Syslog => "Syslog",
        ServiceKind::Dhcp => "DHCP",
        ServiceKind::Diag => crate::tr!("Diagnose", "Diagnostics"),
    }
}

pub fn service_color(kind: ServiceKind) -> Color32 {
    let c = p();
    match kind {
        ServiceKind::Core => c.muted,
        ServiceKind::Tftp => c.accent,
        ServiceKind::Http => c.green,
        ServiceKind::Syslog => c.violet,
        ServiceKind::Dhcp => c.orange,
        ServiceKind::Diag => c.yellow,
    }
}

const ICON_SVG: &[u8] = include_bytes!("../../assets/tftp_icon.svg");

/// Rendert das Emblem (`tftp_icon.svg`) als RGBA. `premultiplied` für Texturen,
/// sonst mit getrenntem Alpha (für das Fenster-Icon).
fn render_icon(size: u32, premultiplied: bool) -> Option<Vec<u8>> {
    let tree = resvg::usvg::Tree::from_data(ICON_SVG, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
    let s = tree.size();
    let t =
        resvg::tiny_skia::Transform::from_scale(size as f32 / s.width(), size as f32 / s.height());
    resvg::render(&tree, t, &mut pixmap.as_mut());
    if premultiplied {
        return Some(pixmap.take());
    }
    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

pub fn icon_data(size: u32) -> Option<egui::IconData> {
    Some(egui::IconData {
        rgba: render_icon(size, false)?,
        width: size,
        height: size,
    })
}

pub fn emblem_texture(ctx: &egui::Context, logical: f32) -> Option<egui::TextureHandle> {
    let px = (logical * ctx.pixels_per_point()).round().max(16.0) as u32;
    let rgba = render_icon(px, true)?;
    let image = egui::ColorImage::from_rgba_premultiplied([px as usize, px as usize], &rgba);
    Some(ctx.load_texture("tftp-ng-emblem", image, egui::TextureOptions::LINEAR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_is_readable() {
        assert_eq!(PALETTES.len(), ThemeId::ALL.len());
        for (id, c) in ThemeId::ALL.iter().zip(PALETTES.iter()) {
            let k = |a, b| contrast(a, b);
            assert!(k(c.text, c.bg) >= 4.5, "{id:?}: Text auf Fläche");
            assert!(k(c.text, c.bg_deep) >= 4.5, "{id:?}: Text auf Eingabefeld");
            assert!(k(c.text, c.surface) >= 4.5, "{id:?}: Text auf Knopf");
            // Gedämpfter Text ist meist klein (Hinweise) – dafür gilt WCAG AA mit 4.5:1,
            // auf der Fläche wie im Eingabefeld.
            for (name, bg) in [("Fläche", c.bg), ("Eingabefeld", c.bg_deep)] {
                let r = k(c.muted, bg);
                assert!(r >= 4.5, "{id:?}: gedämpfter Text auf {name} nur {r:.2}:1");
            }
            for (name, col) in [
                ("accent", c.accent),
                ("green", c.green),
                ("red", c.red),
                ("yellow", c.yellow),
                ("violet", c.violet),
                ("orange", c.orange),
            ] {
                assert!(
                    k(col, c.bg) >= 3.0,
                    "{id:?}: {name} auf Fläche ({:.2})",
                    k(col, c.bg)
                );
            }
            for fill in [c.green_fill, c.red_fill] {
                assert!(k(on(fill), fill) >= 3.0, "{id:?}: Schrift auf Füllung");
            }
            assert!(k(c.strong, c.bg) >= 4.5, "{id:?}: fetter Text auf Fläche");
            assert!(
                k(c.strong, c.selection) >= 3.0,
                "{id:?}: fetter Text auf Auswahl"
            );
            assert!(k(c.text, c.selection) >= 3.0, "{id:?}: Text auf Auswahl");
            assert_eq!(
                c.dark,
                luminance(c.bg) < luminance(c.text),
                "{id:?}: hell/dunkel"
            );
        }
    }

    #[test]
    fn icon_renders() {
        let rgba = render_icon(32, false).unwrap();
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert!(
            rgba.chunks(4).any(|p| p[3] == 255),
            "Icon ist komplett transparent"
        );
    }
}
