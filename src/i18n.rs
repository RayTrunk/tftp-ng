//! Zweisprachige Oberfläche (Deutsch/Englisch).
//!
//! Texte stehen direkt im Code, beide Sprachen nebeneinander:
//! `tr!("Starten", "Start")` liefert `&'static str`, `trf!("{n} Dateien", "{n} files")`
//! einen `String` (wie `format!`, auch mit eingefangenen Variablen). Damit prüft der Compiler
//! Platzhalter in beiden Sprachen, und kein Text kann einer Übersetzung "verloren gehen".
//!
//! Ohne Aufruf von [`set`] (z. B. in Unit-Tests) gilt Deutsch.

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

/// Spracheinstellung in Konfiguration und CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// Sprache des Betriebssystems (Deutsch, wenn dieses Deutsch spricht, sonst Englisch).
    #[default]
    Auto,
    De,
    En,
}

/// Tatsächlich verwendete Sprache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    De,
    En,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

impl Language {
    pub const ALL: [Self; 3] = [Self::Auto, Self::De, Self::En];

    pub fn resolve(self) -> Lang {
        match self {
            Self::Auto => detect(),
            Self::De => Lang::De,
            Self::En => Lang::En,
        }
    }

    /// Bezeichnung für Auswahllisten.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => crate::tr!("Automatisch (System)", "Automatic (system)"),
            Self::De => "Deutsch",
            Self::En => "English",
        }
    }
}

/// Setzt die Sprache für das ganze Programm.
pub fn set(language: Language) {
    let v = match language.resolve() {
        Lang::De => 0,
        Lang::En => 1,
    };
    CURRENT.store(v, Ordering::Relaxed);
}

pub fn current() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 {
        Lang::En
    } else {
        Lang::De
    }
}

/// Sprache des Systems: Umgebungsvariablen (`LC_ALL`, `LC_MESSAGES`, `LANG`), unter Windows
/// sonst die Sprache der Benutzeroberfläche.
pub fn detect() -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var)
            && !v.is_empty()
        {
            return from_locale(&v);
        }
    }
    os_language().unwrap_or(Lang::En)
}

fn from_locale(locale: &str) -> Lang {
    if locale.to_ascii_lowercase().starts_with("de") {
        Lang::De
    } else {
        Lang::En
    }
}

#[cfg(windows)]
fn os_language() -> Option<Lang> {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    // SAFETY: keine Vorbedingungen.
    let id = unsafe { GetUserDefaultUILanguage() };
    // Primäre Sprach-ID = untere 10 Bit; 0x07 = Deutsch.
    Some(if id & 0x3ff == 0x07 {
        Lang::De
    } else {
        Lang::En
    })
}

#[cfg(not(windows))]
fn os_language() -> Option<Lang> {
    None
}

/// Übersetzter fester Text: `tr!("Deutsch", "English")`.
#[macro_export]
macro_rules! tr {
    ($de:literal, $en:literal $(,)?) => {
        match $crate::i18n::current() {
            $crate::i18n::Lang::De => $de,
            $crate::i18n::Lang::En => $en,
        }
    };
}

/// Übersetzter formatierter Text: `trf!("{n} Dateien", "{n} files")` oder mit Argumenten
/// `trf!("{} Dateien", "{} files", n)`.
#[macro_export]
macro_rules! trf {
    ($de:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        match $crate::i18n::current() {
            $crate::i18n::Lang::De => format!($de $(, $arg)*),
            $crate::i18n::Lang::En => format!($en $(, $arg)*),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_strings() {
        assert_eq!(from_locale("de_DE.UTF-8"), Lang::De);
        assert_eq!(from_locale("de-AT"), Lang::De);
        assert_eq!(from_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(from_locale("C.UTF-8"), Lang::En);
    }

    #[test]
    fn default_is_german_and_macros_format() {
        // Tests setzen die Sprache nie um; ohne `set` gilt Deutsch.
        assert_eq!(current(), Lang::De);
        let n = 3;
        assert_eq!(tr!("Ja", "Yes"), "Ja");
        assert_eq!(trf!("{n} Dateien", "{n} files"), "3 Dateien");
        assert_eq!(trf!("{} von {}", "{} of {}", 1, 2), "1 von 2");
    }
}
