//! Lädt die Bootdateien von iPXE und wimboot von den offiziellen Quellen ins Root-Verzeichnis.
//!
//! tftp-NG liefert diese Dateien nicht selbst aus (GPL-2.0, eigene Release-Zyklen). Der Nutzer
//! holt sie mit einem Klick bzw. `--download-ipxe` direkt von GitHub. Geladen werden feste
//! Release-Versionen, deren SHA-256 hier hinterlegt ist: Eine manipulierte Datei würde sonst an
//! jeden PXE-Client verteilt. Nur HTTPS, auch bei Weiterleitungen.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};

use crate::config::BootFiles;

/// Obergrenze je Download; das iPXE-Paket ist gut 11 MiB groß.
const MAX_SIZE: u64 = 32 * 1024 * 1024;

/// iPXE-Release mit allen Bootdateien (BIOS, UEFI x64, UEFI ARM64 …).
pub const IPXE_BUNDLE_URL: &str =
    "https://github.com/ipxe/ipxe/releases/download/v2.0.0/ipxeboot.tar.gz";
const IPXE_BUNDLE_SHA256: &str = "01a526d4cc791fc30362259c609d6c506cc64a7bdff51b9a5eb788354e17eee1";

const UNDIONLY: Source = Source::IpxeBundle {
    member: "ipxeboot/x86_64/undionly.kpxe",
    sha256: "4186562d21ff54e970d905751c9f36d628e73a51a94afe4a6a42f925b0df448c",
};
const IPXE_X64: Source = Source::IpxeBundle {
    member: "ipxeboot/x86_64/ipxe.efi",
    sha256: "868aa34057ff416ebf2fdfb5781de035e2c540477c04039198a9f8a9c6130034",
};
const IPXE_ARM64: Source = Source::IpxeBundle {
    member: "ipxeboot/arm64/ipxe.efi",
    sha256: "a9cb6df506a68f3afa4bb94cf6cb8e3862a5a2ff3bf1d8027fea83f7e1d49217",
};
const WIMBOOT: Source = Source::File {
    url: "https://github.com/ipxe/wimboot/releases/download/v2.9.0/wimboot",
    sha256: "5f067ccdc4d084d5bf77b6c853bd0f8402dfc2b4cd1b103d358993ae97fae8e3",
};

/// Herkunft einer Bootdatei, jeweils mit fester Prüfsumme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Einzeldatei unter einer festen Release-Adresse.
    File {
        url: &'static str,
        sha256: &'static str,
    },
    /// Datei aus dem iPXE-Release-Paket; geprüft werden Paket und Datei.
    IpxeBundle {
        member: &'static str,
        sha256: &'static str,
    },
}

impl Source {
    /// Für Tooltip und Log: woher die Datei kommt.
    pub fn describe(&self) -> String {
        match self {
            Source::File { url, .. } => (*url).to_string(),
            Source::IpxeBundle { member, .. } => format!("{IPXE_BUNDLE_URL} → {member}"),
        }
    }
}

/// Eine herunterzuladende Datei: Name im Root und Quelle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootDownload {
    pub name: String,
    pub source: Source,
}

/// Dateien für die Bootfiles eines Profils: iPXE für BIOS, UEFI x64 und UEFI ARM64 unter den
/// dort eingetragenen Namen, dazu `wimboot`. Einträge, die keine einfachen Dateinamen im Root
/// sind (leer, URL, Unterverzeichnis), werden übersprungen.
pub fn plan(boot: &BootFiles) -> Vec<BootDownload> {
    let mut out: Vec<BootDownload> = Vec::new();
    for (name, source) in [
        (boot.bios.as_str(), UNDIONLY),
        (boot.uefi_x64.as_str(), IPXE_X64),
        (boot.uefi_arm64.as_str(), IPXE_ARM64),
        (crate::vfs::bootmenu::WIMBOOT, WIMBOOT),
    ] {
        let name = name.trim();
        if is_plain_file_name(name) && !out.iter().any(|d| d.name.eq_ignore_ascii_case(name)) {
            out.push(BootDownload {
                name: name.to_string(),
                source,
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
        .timeout_global(Some(Duration::from_secs(120)))
        .https_only(true)
        .max_redirects(5)
        .user_agent(concat!("tftp-ng/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent();
    // Das iPXE-Paket wird höchstens einmal geladen, auch wenn mehrere Dateien daraus fehlen.
    let mut bundle: Option<std::result::Result<Vec<u8>, String>> = None;
    plan.iter()
        .map(|d| (d.name.clone(), download_one(&agent, root, d, &mut bundle)))
        .collect()
}

fn download_one(
    agent: &ureq::Agent,
    root: &Path,
    d: &BootDownload,
    bundle: &mut Option<std::result::Result<Vec<u8>, String>>,
) -> Result<Fetched> {
    let target = root.join(&d.name);
    if target.exists() {
        return Ok(Fetched::Kept(target));
    }
    let body = match d.source {
        Source::File { url, sha256 } => {
            let body = get(agent, url)?;
            verify(&body, sha256, url)?;
            body
        }
        Source::IpxeBundle { member, sha256 } => {
            let tar = bundle.get_or_insert_with(|| {
                get(agent, IPXE_BUNDLE_URL)
                    .and_then(|b| verify(&b, IPXE_BUNDLE_SHA256, IPXE_BUNDLE_URL).map(|()| b))
                    .map_err(|e| format!("{e:#}"))
            });
            let tar = tar.as_ref().map_err(|e| anyhow!("{e}"))?;
            let body = extract(tar, member)?;
            verify(&body, sha256, member)?;
            body
        }
    };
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

fn get(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>> {
    agent
        .get(url)
        .call()
        .with_context(|| url.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_SIZE)
        .read_to_vec()
        .with_context(|| url.to_string())
}

/// Holt eine Datei aus einem `.tar.gz` im Speicher.
fn extract(targz: &[u8], member: &str) -> Result<Vec<u8>> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(targz));
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.to_string_lossy().replace('\\', "/");
        if entry.header().entry_type().is_file() && path == member {
            let mut out = Vec::new();
            entry.by_ref().take(MAX_SIZE).read_to_end(&mut out)?;
            return Ok(out);
        }
    }
    bail!(crate::trf!(
        "{member} fehlt im iPXE-Paket",
        "{member} is missing from the iPXE bundle"
    ))
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn verify(data: &[u8], expected: &str, what: &str) -> Result<()> {
    let got = sha256_hex(data);
    if got != expected {
        bail!(crate::trf!(
            "Prüfsumme von {what} stimmt nicht (erwartet {expected}, erhalten {got}). Datei verworfen.",
            "Checksum mismatch for {what} (expected {expected}, got {got}). File discarded."
        ));
    }
    Ok(())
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
        assert_eq!(plan(&custom)[0].source, UNDIONLY);
    }

    #[test]
    fn all_sources_are_pinned_https_releases() {
        let hex = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        assert!(hex(IPXE_BUNDLE_SHA256));
        assert!(IPXE_BUNDLE_URL.starts_with("https://") && !IPXE_BUNDLE_URL.contains("latest"));
        for s in [UNDIONLY, IPXE_X64, IPXE_ARM64, WIMBOOT] {
            match s {
                Source::File { url, sha256 } => {
                    assert!(
                        url.starts_with("https://") && !url.contains("latest"),
                        "{url}"
                    );
                    assert!(hex(sha256), "{url}");
                }
                Source::IpxeBundle { member, sha256 } => {
                    assert!(member.starts_with("ipxeboot/"), "{member}");
                    assert!(hex(sha256), "{member}");
                }
            }
        }
    }

    #[test]
    fn checksum_mismatch_is_rejected() {
        // SHA-256("abc") aus FIPS 180-2.
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_hex(b"abc"), abc);
        assert!(verify(b"abc", abc, "abc").is_ok());
        let err = verify(b"abd", abc, "abc").unwrap_err().to_string();
        assert!(err.contains("abc"), "{err}");
    }

    #[test]
    fn extracts_member_from_tar_gz() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut gz);
            for (path, data) in [
                ("ipxeboot/x86_64/ipxe.efi", &b"x64"[..]),
                ("ipxeboot/arm64/ipxe.efi", &b"arm"[..]),
            ] {
                let mut h = tar::Header::new_gnu();
                h.set_size(data.len() as u64);
                h.set_mode(0o644);
                h.set_cksum();
                tar.append_data(&mut h, path, data).unwrap();
            }
            tar.finish().unwrap();
        }
        let targz = gz.finish().unwrap();
        assert_eq!(extract(&targz, "ipxeboot/arm64/ipxe.efi").unwrap(), b"arm");
        assert_eq!(extract(&targz, "ipxeboot/x86_64/ipxe.efi").unwrap(), b"x64");
        assert!(extract(&targz, "ipxeboot/x86_64/undionly.kpxe").is_err());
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
            source: Source::File {
                url: "https://127.0.0.1:9/never",
                sha256: "00",
            },
        }];
        let res = download_all(dir.path(), &plan);
        assert_eq!(res.len(), 1);
        assert_eq!(*res[0].1.as_ref().unwrap(), Fetched::Kept(own.clone()));
        assert_eq!(std::fs::read(&own).unwrap(), b"GRUB");
    }
}
