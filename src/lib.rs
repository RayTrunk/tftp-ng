//! tftp-NG – portabler TFTP/HTTP/Syslog/DHCP-PXE-Server.
//!
//! Die gesamte Logik liegt in dieser Library, damit sie von `main.rs` (CLI/GUI) und
//! von Integrationstests gleichermaßen genutzt werden kann.

pub mod app;
pub mod cli;
pub mod config;
pub mod diag;
pub mod fetch;
#[cfg(feature = "gui")]
pub mod gui;
pub mod i18n;
pub mod logging;
pub mod net;
pub mod oui;
pub mod security;
pub mod servers;
pub mod shutdown;
pub mod state;
pub mod supervisor;
pub mod vfs;

/// Anzeigename in UI und Logs.
pub const DISPLAY_NAME: &str = "tftp-NG";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Autor (aus `Cargo.toml`).
pub const AUTHOR: &str = env!("CARGO_PKG_AUTHORS");
/// Urheberrechtsvermerk für GUI, CLI und Logs.
pub const COPYRIGHT: &str = concat!("© 2026 ", env!("CARGO_PKG_AUTHORS"));
/// SPDX-Lizenzausdruck: wahlweise MIT oder Apache-2.0.
pub const LICENSE: &str = env!("CARGO_PKG_LICENSE");
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
/// Projektseite; die deutsche Fassung liegt unter `de/`.
pub const HOMEPAGE: &str = env!("CARGO_PKG_HOMEPAGE");

/// Projektseite in der aktuellen Sprache.
pub fn homepage() -> &'static str {
    match i18n::current() {
        i18n::Lang::De => concat!(env!("CARGO_PKG_HOMEPAGE"), "de/"),
        i18n::Lang::En => HOMEPAGE,
    }
}
