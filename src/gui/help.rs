//! Tab "Hilfe": die Hilfeseite in der gewählten Sprache, gegliedert nach Kapiteln mit Suche.
//!
//! Die Texte stehen als Markdown in `docs/help.de.md` und `docs/help.en.md` und werden ins
//! Programm eingebettet. Gelesen wird nur die Teilmenge, die diese Dateien brauchen:
//! `##`-Kapitel, `###`-Unterüberschriften, Absätze, Listen, Tabellen, Codeblöcke sowie
//! `**fett**`, `` `Code` `` und `https://`-Links im Fließtext.

use eframe::egui::{self, Align, Layout, RichText, Ui, vec2};

use super::{GuiApp, theme, widgets};
use crate::i18n::Lang;
use crate::tr;

const HELP_DE: &str = include_str!("../../docs/help.de.md");
const HELP_EN: &str = include_str!("../../docs/help.en.md");

pub fn show(app: &mut GuiApp, ui: &mut Ui) {
    let text = match crate::i18n::current() {
        Lang::De => HELP_DE,
        Lang::En => HELP_EN,
    };
    let chapters = chapters(text);
    let query = app.help_search.trim().to_lowercase();
    let visible: Vec<usize> = (0..chapters.len())
        .filter(|&i| query.is_empty() || chapters[i].matches(&query))
        .collect();
    if !visible.contains(&app.help_chapter)
        && let Some(&first) = visible.first()
    {
        app.help_chapter = first;
    }

    ui.horizontal_top(|ui| {
        let height = ui.available_height();
        ui.allocate_ui_with_layout(vec2(230.0, height), Layout::top_down(Align::Min), |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut app.help_search)
                    .hint_text(tr!("Hilfe durchsuchen", "Search help"))
                    .desired_width(f32::INFINITY),
            )
            .accessible_name(tr!("Hilfe durchsuchen", "Search help"));
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("help-toc")
                .show(ui, |ui| {
                    for &i in &visible {
                        let selected = i == app.help_chapter;
                        let label = RichText::new(chapters[i].title).color(if selected {
                            theme::p().strong
                        } else {
                            theme::p().text
                        });
                        if ui.selectable_label(selected, label).clicked() {
                            app.help_chapter = i;
                        }
                    }
                    if visible.is_empty() {
                        widgets::hint(ui, tr!("Kein Kapitel gefunden.", "No chapter found."));
                    }
                });
        });
        ui.separator();
        ui.vertical(|ui| {
            egui::ScrollArea::vertical()
                .id_salt(("help-body", app.help_chapter))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_max_width(760.0_f32.min(ui.available_width()));
                    if let Some(ch) = visible
                        .contains(&app.help_chapter)
                        .then(|| &chapters[app.help_chapter])
                    {
                        ui.label(
                            RichText::new(ch.title)
                                .size(20.0)
                                .strong()
                                .color(theme::p().strong),
                        );
                        ui.add_space(6.0);
                        for block in parse_blocks(ch.body) {
                            render_block(ui, &block);
                            ui.add_space(6.0);
                        }
                    }
                });
        });
    });
}

/// Ein `##`-Kapitel der Hilfeseite.
#[derive(Debug, PartialEq, Eq)]
struct Chapter<'a> {
    title: &'a str,
    body: &'a str,
}

impl Chapter<'_> {
    /// `query` ist bereits kleingeschrieben.
    fn matches(&self, query: &str) -> bool {
        self.title.to_lowercase().contains(query) || self.body.to_lowercase().contains(query)
    }
}

/// Teilt den Text an den `##`-Überschriften; alles davor (Seitentitel) entfällt.
fn chapters(text: &str) -> Vec<Chapter<'_>> {
    let mut starts = Vec::new();
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with("## ") {
            starts.push(pos);
        }
        pos += line.len();
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &s)| {
            let end = starts.get(k + 1).copied().unwrap_or(text.len());
            let chunk = &text[s..end];
            let (head, body) = chunk.split_once('\n').unwrap_or((chunk, ""));
            Chapter {
                title: head[3..].trim(),
                body: body.trim_matches(['\n', '\r']),
            }
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum Block {
    Heading(String),
    Paragraph(String),
    /// Listeneintrag; `marker` ist `•` oder die Nummer mit Punkt.
    Item {
        marker: String,
        text: String,
    },
    Code(String),
    Table(Vec<Vec<String>>),
}

fn parse_blocks(body: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let mut lines = body.lines().peekable();
    let flush = |para: &mut Vec<&str>, out: &mut Vec<Block>| {
        if !para.is_empty() {
            out.push(Block::Paragraph(para.join(" ")));
            para.clear();
        }
    };
    while let Some(line) = lines.next() {
        let t = line.trim();
        if t.is_empty() {
            flush(&mut para, &mut out);
        } else if t.starts_with("```") {
            flush(&mut para, &mut out);
            let mut code = Vec::new();
            for l in lines.by_ref() {
                if l.trim_start().starts_with("```") {
                    break;
                }
                code.push(l.trim_end());
            }
            out.push(Block::Code(code.join("\n")));
        } else if let Some(h) = t.strip_prefix("### ") {
            flush(&mut para, &mut out);
            out.push(Block::Heading(h.to_string()));
        } else if t.starts_with('|') {
            flush(&mut para, &mut out);
            let mut rows = vec![table_row(t)];
            while let Some(l) = lines.peek().map(|l| l.trim())
                && l.starts_with('|')
            {
                rows.push(table_row(l));
                lines.next();
            }
            // Die Trennzeile `|---|---|` ist keine Zeile der Tabelle.
            rows.retain(|r| {
                !r.iter()
                    .all(|c| !c.is_empty() && c.chars().all(|ch| "-: ".contains(ch)))
            });
            out.push(Block::Table(rows));
        } else if let Some(item) = t.strip_prefix("- ") {
            flush(&mut para, &mut out);
            out.push(Block::Item {
                marker: "•".into(),
                text: item.to_string(),
            });
        } else if let Some((num, item)) = t.split_once(". ")
            && !num.is_empty()
            && num.chars().all(|c| c.is_ascii_digit())
        {
            flush(&mut para, &mut out);
            out.push(Block::Item {
                marker: format!("{num}."),
                text: item.to_string(),
            });
        } else {
            para.push(t);
        }
    }
    flush(&mut para, &mut out);
    out
}

fn table_row(line: &str) -> Vec<String> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|c| c.trim().to_string())
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum Span<'a> {
    Text(&'a str),
    Bold(&'a str),
    Code(&'a str),
    Link(&'a str),
}

/// Zerlegt Fließtext in `**fett**`, `` `Code` ``, `https://`-Links und normalen Text.
fn spans(text: &str) -> Vec<Span<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let candidates = [rest.find("**"), rest.find('`'), rest.find("https://")];
        let Some(pos) = candidates.iter().flatten().min().copied() else {
            out.push(Span::Text(rest));
            break;
        };
        if pos > 0 {
            out.push(Span::Text(&rest[..pos]));
        }
        let tail = &rest[pos..];
        if let Some(inner) = tail.strip_prefix("**")
            && let Some(end) = inner.find("**")
        {
            out.push(Span::Bold(&inner[..end]));
            rest = &inner[end + 2..];
        } else if let Some(inner) = tail.strip_prefix('`')
            && let Some(end) = inner.find('`')
        {
            out.push(Span::Code(&inner[..end]));
            rest = &inner[end + 1..];
        } else if tail.starts_with("https://") {
            let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
            // Satzzeichen am Ende gehören nicht zur Adresse.
            let url = tail[..end].trim_end_matches(['.', ',', ';', ':', ')']);
            out.push(Span::Link(url));
            rest = &tail[url.len()..];
        } else {
            // Einzelnes `**` oder `` ` `` ohne Gegenstück: als Text ausgeben.
            let n = if tail.starts_with("**") { 2 } else { 1 };
            out.push(Span::Text(&tail[..n]));
            rest = &tail[n..];
        }
    }
    out
}

fn render_inline(ui: &mut Ui, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for span in spans(text) {
            match span {
                Span::Text(t) => {
                    ui.label(t);
                }
                Span::Bold(t) => {
                    ui.label(RichText::new(t).strong().color(theme::p().strong));
                }
                Span::Code(t) => {
                    ui.label(
                        RichText::new(t)
                            .monospace()
                            .color(theme::p().accent)
                            .background_color(theme::p().bg_deep),
                    );
                }
                Span::Link(url) => {
                    ui.hyperlink_to(url.trim_start_matches("https://"), url);
                }
            }
        }
    });
}

fn render_block(ui: &mut Ui, block: &Block) {
    match block {
        Block::Heading(h) => {
            ui.add_space(4.0);
            ui.label(
                RichText::new(h)
                    .size(16.0)
                    .strong()
                    .color(theme::p().accent),
            );
        }
        Block::Paragraph(p) => render_inline(ui, p),
        Block::Item { marker, text } => {
            ui.horizontal_top(|ui| {
                ui.add_sized(
                    vec2(22.0, 0.0),
                    egui::Label::new(RichText::new(marker).color(theme::p().muted)),
                );
                ui.vertical(|ui| render_inline(ui, text));
            });
        }
        Block::Code(code) => {
            egui::Frame::new()
                .fill(theme::p().bg_deep)
                .stroke(egui::Stroke::new(1.0, theme::p().border))
                .corner_radius(4)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(widgets::mono(code.as_str()));
                });
        }
        Block::Table(rows) => {
            // Feste Spaltenbreiten: Umbrechender Text in einem Grid bekäme sonst nur die
            // Mindestbreite und bräche mitten im Wort um.
            let cols = rows.first().map_or(0, Vec::len).max(1);
            let gap = 16.0;
            let total = ui.available_width() - gap * (cols - 1) as f32;
            let first = if cols > 1 {
                (total * 0.35).min(300.0)
            } else {
                total
            };
            let rest = if cols > 1 {
                (total - first) / (cols - 1) as f32
            } else {
                0.0
            };
            egui::Grid::new(ui.next_auto_id())
                .num_columns(cols)
                .spacing([gap, 8.0])
                .show(ui, |ui| {
                    for (r, row) in rows.iter().enumerate() {
                        for (c, cell) in row.iter().enumerate() {
                            let w = if c == 0 { first } else { rest };
                            ui.allocate_ui_with_layout(
                                vec2(w, 0.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(w);
                                    if r == 0 {
                                        ui.label(RichText::new(cell).color(theme::p().muted));
                                    } else {
                                        render_inline(ui, cell);
                                    }
                                },
                            );
                        }
                        ui.end_row();
                    }
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_have_the_same_chapters() {
        let de = chapters(HELP_DE);
        let en = chapters(HELP_EN);
        assert!(de.len() >= 10, "{} Kapitel", de.len());
        assert_eq!(de.len(), en.len());
        assert_eq!(de[0].title, "Schnellstart");
        assert_eq!(en[0].title, "Quick start");
        for (d, e) in de.iter().zip(&en) {
            // Gleiche Gliederung: gleich viele Blöcke je Kapitel.
            assert!(!d.body.is_empty(), "{}", d.title);
            assert_eq!(
                parse_blocks(d.body).len(),
                parse_blocks(e.body).len(),
                "{} / {}",
                d.title,
                e.title
            );
        }
    }

    #[test]
    fn splits_chapters_and_drops_page_title() {
        let ch = chapters("# Titel\n\nVorwort\n\n## Eins\n\nA\n\n## Zwei\r\nB\r\n");
        assert_eq!(
            ch,
            vec![
                Chapter {
                    title: "Eins",
                    body: "A"
                },
                Chapter {
                    title: "Zwei",
                    body: "B"
                },
            ]
        );
        assert!(chapters("ohne Kapitel").is_empty());
    }

    #[test]
    fn parses_blocks() {
        let body = "Satz eins\nSatz zwei\n\n- Punkt\n1. Schritt\n\n```\na  b\n```\n\
                    ### Unter\n| A | B |\n|---|---|\n| x | y |\n";
        assert_eq!(
            parse_blocks(body),
            vec![
                Block::Paragraph("Satz eins Satz zwei".into()),
                Block::Item {
                    marker: "•".into(),
                    text: "Punkt".into()
                },
                Block::Item {
                    marker: "1.".into(),
                    text: "Schritt".into()
                },
                Block::Code("a  b".into()),
                Block::Heading("Unter".into()),
                Block::Table(vec![
                    vec!["A".into(), "B".into()],
                    vec!["x".into(), "y".into()]
                ]),
            ]
        );
    }

    #[test]
    fn parses_inline_spans() {
        assert_eq!(
            spans("Mit **fett**, `code` und https://ipxe.org/wimboot. Ende"),
            vec![
                Span::Text("Mit "),
                Span::Bold("fett"),
                Span::Text(", "),
                Span::Code("code"),
                Span::Text(" und "),
                Span::Link("https://ipxe.org/wimboot"),
                Span::Text(". Ende"),
            ]
        );
        assert_eq!(
            spans("a ` b"),
            vec![Span::Text("a "), Span::Text("`"), Span::Text(" b")]
        );
    }
}
