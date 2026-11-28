//! Kontrastreicher Dark Mode in der Palette des tftp-NG-Logos (Tailwind "slate").

use eframe::egui::{self, Color32, Stroke, Theme, ThemePreference, Vec2};

use crate::servers::ServiceKind;

pub const BG_DEEP: Color32 = Color32::from_rgb(0x02, 0x06, 0x17);
pub const BG_BAR: Color32 = Color32::from_rgb(0x0b, 0x11, 0x20);
pub const BG: Color32 = Color32::from_rgb(0x0f, 0x17, 0x2a);
pub const STRIPE: Color32 = Color32::from_rgb(0x15, 0x1f, 0x36);
pub const SURFACE: Color32 = Color32::from_rgb(0x1e, 0x29, 0x3b);
pub const SURFACE_HOVER: Color32 = Color32::from_rgb(0x27, 0x34, 0x49);
pub const BORDER: Color32 = Color32::from_rgb(0x33, 0x41, 0x55);
pub const TEXT: Color32 = Color32::from_rgb(0xf1, 0xf5, 0xf9);
pub const WHITE: Color32 = Color32::from_rgb(0xf8, 0xfa, 0xfc);
pub const MUTED: Color32 = Color32::from_rgb(0x94, 0xa3, 0xb8);
pub const DIM: Color32 = Color32::from_rgb(0x47, 0x55, 0x69);
pub const ACCENT: Color32 = Color32::from_rgb(0x38, 0xbd, 0xf8);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(0x02, 0x84, 0xc7);
pub const GREEN: Color32 = Color32::from_rgb(0x34, 0xd3, 0x99);
pub const GREEN_DARK: Color32 = Color32::from_rgb(0x10, 0xb9, 0x81);
pub const RED: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);
pub const RED_DARK: Color32 = Color32::from_rgb(0xb9, 0x1c, 0x1c);
pub const YELLOW: Color32 = Color32::from_rgb(0xfb, 0xbf, 0x24);
pub const VIOLET: Color32 = Color32::from_rgb(0xa7, 0x8b, 0xfa);
pub const ORANGE: Color32 = Color32::from_rgb(0xfb, 0x92, 0x3c);

const ICON_SVG: &[u8] = include_bytes!("../../assets/tftp_icon.svg");

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = BG;
    v.extreme_bg_color = BG_DEEP;
    v.faint_bg_color = STRIPE;
    v.code_bg_color = BG_DEEP;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.selection.bg_fill = ACCENT_DARK;
    v.selection.stroke = Stroke::new(1.0, WHITE);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BG;
    w.noninteractive.weak_bg_fill = BG;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.bg_fill = SURFACE;
    w.inactive.weak_bg_fill = SURFACE;
    w.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.hovered.bg_fill = SURFACE_HOVER;
    w.hovered.weak_bg_fill = SURFACE_HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    w.hovered.fg_stroke = Stroke::new(1.5, WHITE);
    w.active.bg_fill = ACCENT_DARK;
    w.active.weak_bg_fill = ACCENT_DARK;
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.active.fg_stroke = Stroke::new(1.5, WHITE);
    w.open.bg_fill = SURFACE_HOVER;
    w.open.weak_bg_fill = SURFACE_HOVER;

    ctx.set_visuals_of(Theme::Dark, v);
    ctx.set_theme(ThemePreference::Dark);
    ctx.style_mut_of(Theme::Dark, |s| {
        // Keine unnötigen Animationen.
        s.animation_time = 0.0;
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(8.0, 4.0);
        s.spacing.interact_size.y = 24.0;
    });
}

pub fn level_color(level: tracing::Level) -> Color32 {
    match level {
        tracing::Level::ERROR => RED,
        tracing::Level::WARN => YELLOW,
        tracing::Level::INFO => TEXT,
        tracing::Level::DEBUG => MUTED,
        tracing::Level::TRACE => DIM,
    }
}

pub fn service_color(kind: ServiceKind) -> Color32 {
    match kind {
        ServiceKind::Core => MUTED,
        ServiceKind::Tftp => ACCENT,
        ServiceKind::Http => GREEN,
        ServiceKind::Syslog => VIOLET,
        ServiceKind::Dhcp => ORANGE,
        ServiceKind::Diag => YELLOW,
    }
}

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
    fn icon_renders() {
        let rgba = render_icon(32, false).unwrap();
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert!(
            rgba.chunks(4).any(|p| p[3] == 255),
            "Icon ist komplett transparent"
        );
    }
}
