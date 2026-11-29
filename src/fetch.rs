//! Lädt die Bootdateien von iPXE und wimboot von den offiziellen Quellen ins Root-Verzeichnis.
//!
//! tftp-NG liefert diese Dateien nicht selbst aus (GPL-2.0, eigene Release-Zyklen). Der Nutzer
//! holt sie mit einem Klick bzw. `--download-ipxe` direkt von ipxe.org und GitHub.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::config::BootFiles;

/// Obergrenze je Datei; die echten Dateien sind wenige hundert KiB bis gut 1 MiB groß.
const MAX_SIZE: u64 = 16 * 1024 * 1024;

/// Eine herunterzuladende Datei: Name im Root und Quelle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootDownload {
    pub name: String,
    pub url: &'static str,
}

pub const UNDIONLY_URL: &str = "https://boot.ipxe.org/undionly.kpxe";
pub const IPXE_X64_URL: &str = "https://boot.ipxe.org/x86_64-efi/ipxe.efi";
pub const IPXE_ARM64_URL: &str = "https://boot.ipxe.org/arm64-efi/ipxe.efi";
pub const WIMBOOT_URL: &str = "https://github.com/ipxe/wimboot/releases/latest/download/wimboot";

/// Dateien für die Bootfiles eines Profils: iPXE für BIOS, UEFI x64 und UEFI ARM64 unter den
/// dort eingetragenen Namen, dazu `wimboot`. Einträge, die keine einfachen Dateinamen im Root
/// sind (leer, URL, Unterverzeichnis), werden übersprungen.
pub fn plan(boot: &BootFiles) -> Vec<BootDownload> {
    let mut out: Vec<BootDownload> = Vec::new();
    for (name, url) in [
        (boot.bios.as_str(), UNDIONLY_URL),
        (boot.uefi_x64.as_str(), IPXE_X64_URL),
        (boot.uefi_arm64.as_str(), IPXE_ARM64_URL),
        (crate::vfs::bootmenu::WIMBOOT, WIMBOOT_URL),
    ] {
        let name = name.trim();
        if is_plain_file_name(name) && !out.iter().any(|d| d.name.eq_ignore_ascii_case(name)) {
            out.push(BootDownload {
                name: name.to_string(),
                url,
            });
        }
    }
    out
}

fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

/// Ergebnis für eine Datei aus dem Plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// Neu heruntergeladen und abgelegt.
    Written { path: PathBuf, size: u64 },
    /// Eine Datei dieses Namens lag schon im Root und bleibt unverändert. Ob sie iPXE ist,
    /// lässt sich nicht sicher erkennen (`undionly.kpxe` ist komprimiert); sie könnte auch
    /// GRUB, shim oder ein eigenes iPXE-Build sein.
    Kept(PathBuf),
}

/// Lädt alle Dateien aus `plan` nach `root`. Vorhandene Dateien werden nie ersetzt, auch nicht,
/// wenn sie während des Downloads entstehen. Liefert je Datei das Ergebnis oder den Fehler.
pub fn download_all(root: &Path, plan: &[BootDownload]) -> Vec<(String, Result<Fetched>)> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent(concat!("tftp-ng/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent();
    plan.iter()
        .map(|d| (d.name.clone(), download_one(&agent, root, d)))
        .collect()
}

fn download_one(agent: &ureq::Agent, root: &Path, d: &BootDownload) -> Result<Fetched> {
    let target = root.join(&d.name);
    if target.exists() {
        return Ok(Fetched::Kept(target));
    }
    let body = agent
        .get(d.url)
        .call()
        .with_context(|| d.url.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_SIZE)
        .read_to_vec()
        .with_context(|| d.url.to_string())?;
    check_payload(&body)?;
    std::fs::create_dir_all(root)?;
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    tmp.write_all(&body)?;
    tmp.as_file().sync_all()?;
    match tmp.persist_noclobber(&target) {
        Ok(_) => Ok(Fetched::Written {
            path: target,
            size: body.len() as u64,
        }),
        // In der Zwischenzeit angelegt: die fremde Datei gewinnt.
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(Fetched::Kept(target)),
        Err(e) => Err(e.error).with_context(|| target.display().to_string()),
    }
}

/// Grobe Plausibilitätsprüfung: keine leere Antwort und keine HTML-Fehlerseite.
fn check_payload(body: &[u8]) -> Result<()> {
    if body.len() < 1024 {
        bail!(crate::trf!(
            "Antwort zu klein ({} Bytes)",
            "Response too small ({} bytes)",
            body.len()
        ));
    }
    let head = String::from_utf8_lossy(&body[..body.len().min(256)]).to_ascii_lowercase();
    if head.trim_start().starts_with('<') || head.contains("<html") {
        bail!(crate::tr!(
            "Server lieferte eine Webseite statt der Datei",
            "Server returned a web page instead of the file"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_follows_profile_boot_files() {
        let names = |b: &BootFiles| plan(b).into_iter().map(|d| d.name).collect::<Vec<_>>();
        let boot = BootFiles::default();
        assert_eq!(
            names(&boot),
            ["undionly.kpxe", "ipxe.efi", "bootaa64.efi", "wimboot"]
        );

        let custom = BootFiles {
            bios: "undionly.kpxe".into(),
            uefi_x64: "http://10.0.0.1/ipxe.efi".into(),
            uefi_arm64: String::new(),
            ..BootFiles::default()
        };
        assert_eq!(names(&custom), ["undionly.kpxe", "wimboot"]);
        assert_eq!(plan(&custom)[0].url, UNDIONLY_URL);
    }

    #[test]
    fn rejects_unusable_names_and_payloads() {
        for bad in ["", "..", "efi/ipxe.efi", "C:\\x.efi", "a\\b"] {
            assert!(!is_plain_file_name(bad), "{bad}");
        }
        assert!(is_plain_file_name("ipxe.efi"));
        assert!(check_payload(b"tiny").is_err());
        let mut html = b"<!DOCTYPE html><html>".to_vec();
        html.resize(4096, b' ');
        assert!(check_payload(&html).is_err());
        assert!(check_payload(&[0x4d, 0x5a].repeat(1024)).is_ok());
    }

    #[test]
    fn existing_files_are_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("bootaa64.efi");
        std::fs::write(&own, b"GRUB").unwrap();
        // Die URL ist unerreichbar: Ein Download würde scheitern, also darf keiner stattfinden.
        let plan = [BootDownload {
            name: "bootaa64.efi".into(),
            url: "http://127.0.0.1:9/never",
        }];
        let res = download_all(dir.path(), &plan);
        assert_eq!(res.len(), 1);
        assert_eq!(*res[0].1.as_ref().unwrap(), Fetched::Kept(own.clone()));
        assert_eq!(std::fs::read(&own).unwrap(), b"GRUB");
    }
}
