//! Minimaler ISO9660-Leser (read-only) für den virtuellen ISO-Mount.
//!
//! Unterstützt: Primary Volume Descriptor, Joliet (UCS-2-Namen), Rock-Ridge-`NM`-Namen
//! sowie Multi-Extent-Dateien mit zusammenhängenden Extents. Dateiinhalte werden nicht
//! kopiert – der Aufrufer liest direkt den Byte-Bereich aus dem Image.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::state::lock;

const SECTOR: u64 = 2048;
/// Schutz gegen kaputte Images: größere Verzeichnisse werden abgelehnt.
const MAX_DIR_SIZE: u32 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsoEntry {
    pub name: String,
    pub is_dir: bool,
    pub lba: u32,
    pub size: u64,
}

impl IsoEntry {
    /// Byte-Offset des Inhalts im Image.
    pub fn offset(&self) -> u64 {
        u64::from(self.lba) * SECTOR
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameMode {
    Iso,
    Joliet,
}

#[derive(Debug)]
pub struct IsoImage {
    path: PathBuf,
    root: IsoEntry,
    mode: NameMode,
    cache: Mutex<HashMap<u32, Arc<Vec<IsoEntry>>>>,
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

impl IsoImage {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut f = File::open(path)?;
        let mut sector = vec![0u8; SECTOR as usize];
        let mut pvd_root = None;
        let mut joliet_root = None;

        for i in 16..80u64 {
            f.seek(SeekFrom::Start(i * SECTOR))?;
            if f.read_exact(&mut sector).is_err() {
                break;
            }
            if &sector[1..6] != b"CD001" {
                return Err(invalid(crate::tr!(
                    "keine ISO9660-Signatur",
                    "no ISO9660 signature"
                )));
            }
            match sector[0] {
                1 => pvd_root = parse_record(&sector[156..190], NameMode::Iso).map(|(e, _)| e),
                2 if matches!(&sector[88..91], b"%/@" | b"%/C" | b"%/E") => {
                    joliet_root = parse_record(&sector[156..190], NameMode::Joliet).map(|(e, _)| e)
                }
                255 => break,
                _ => {}
            }
        }

        let pvd_root = pvd_root.ok_or_else(|| {
            invalid(crate::tr!(
                "kein Primary Volume Descriptor",
                "no primary volume descriptor"
            ))
        })?;
        let mut img = Self {
            path: path.to_path_buf(),
            root: IsoEntry {
                name: String::new(),
                ..pvd_root
            },
            mode: NameMode::Iso,
            cache: Mutex::new(HashMap::new()),
        };
        // Rock Ridge liefert die vollständigen POSIX-Namen; ohne RR ist Joliet besser
        // als die kurzen 8.3-Namen der reinen ISO9660-Ebene.
        if let Some(jroot) = joliet_root {
            let (_, has_rr) = img.read_dir_raw(&img.root)?;
            if !has_rr {
                img.root = IsoEntry {
                    name: String::new(),
                    ..jroot
                };
                img.mode = NameMode::Joliet;
            }
        }
        Ok(img)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn root(&self) -> &IsoEntry {
        &self.root
    }

    pub fn read_dir(&self, dir: &IsoEntry) -> io::Result<Arc<Vec<IsoEntry>>> {
        if let Some(hit) = lock(&self.cache).get(&dir.lba) {
            return Ok(hit.clone());
        }
        let (entries, _) = self.read_dir_raw(dir)?;
        let entries = Arc::new(entries);
        lock(&self.cache).insert(dir.lba, entries.clone());
        Ok(entries)
    }

    /// Liest ein Verzeichnis; zweiter Wert: ob Rock-Ridge-Namen gefunden wurden.
    fn read_dir_raw(&self, dir: &IsoEntry) -> io::Result<(Vec<IsoEntry>, bool)> {
        if !dir.is_dir {
            return Err(invalid(crate::tr!("kein Verzeichnis", "not a directory")));
        }
        let size = u32::try_from(dir.size).unwrap_or(u32::MAX);
        if size > MAX_DIR_SIZE {
            return Err(invalid(crate::tr!(
                "Verzeichnis zu groß",
                "directory too large"
            )));
        }
        let mut data = vec![0u8; size as usize];
        let mut f = File::open(&self.path)?;
        f.seek(SeekFrom::Start(dir.offset()))?;
        f.read_exact(&mut data)?;

        let mut out: Vec<IsoEntry> = Vec::new();
        let mut any_rr = false;
        let mut pending_multi = false;
        let mut pos = 0usize;
        while pos < data.len() {
            let len = data[pos] as usize;
            if len == 0 {
                // Rest des Sektors ist Padding.
                pos = (pos / SECTOR as usize + 1) * SECTOR as usize;
                continue;
            }
            let Some(rec) = data.get(pos..pos + len) else {
                break;
            };
            pos += len;
            let Some((entry, rr)) = parse_record(rec, self.mode) else {
                continue;
            };
            any_rr |= rr;
            let multi = rec[25] & 0x80 != 0;
            if pending_multi
                && let Some(prev) = out.last_mut()
                && prev.name == entry.name
            {
                // Folge-Extent einer Multi-Extent-Datei: nur zusammenhängende Extents unterstützt.
                if prev.offset() + prev.size == entry.offset() {
                    prev.size += entry.size;
                } else {
                    out.pop();
                }
            } else if !entry.name.is_empty() {
                out.push(entry);
            }
            pending_multi = multi;
        }
        Ok((out, any_rr))
    }

    /// Sucht einen Pfad (case-insensitive). Leere Komponenten = Wurzel.
    pub fn lookup(&self, parts: &[String]) -> io::Result<Option<IsoEntry>> {
        let mut cur = self.root.clone();
        for part in parts {
            if !cur.is_dir {
                return Ok(None);
            }
            let entries = self.read_dir(&cur)?;
            let wanted = part.to_lowercase();
            match entries.iter().find(|e| e.name.to_lowercase() == wanted) {
                Some(e) => cur = e.clone(),
                None => return Ok(None),
            }
        }
        Ok(Some(cur))
    }
}

/// Parst einen Directory Record. Liefert `None` für `.`/`..` und defekte Einträge.
fn parse_record(rec: &[u8], mode: NameMode) -> Option<(IsoEntry, bool)> {
    if rec.len() < 34 {
        return None;
    }
    let lba = u32::from_le_bytes(rec[2..6].try_into().ok()?);
    let size = u32::from_le_bytes(rec[10..14].try_into().ok()?);
    let is_dir = rec[25] & 0x02 != 0;
    let nlen = rec[32] as usize;
    let raw_name = rec.get(33..33 + nlen)?;

    // `.` (0x00) und `..` (0x01): leerer Name. Der Root-Record im Volume Descriptor
    // braucht genau diesen Eintrag; beim Verzeichnislesen werden leere Namen übersprungen.
    if nlen == 1 && (raw_name[0] == 0 || raw_name[0] == 1) {
        return Some((
            IsoEntry {
                name: String::new(),
                is_dir,
                lba,
                size: u64::from(size),
            },
            false,
        ));
    }

    let mut rr = false;
    let name = match mode {
        NameMode::Joliet => {
            let units: Vec<u16> = raw_name
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            strip_version(&String::from_utf16_lossy(&units))
        }
        NameMode::Iso => {
            let su_start = 33 + nlen + usize::from(nlen.is_multiple_of(2));
            match rec.get(su_start..).and_then(rock_ridge_name) {
                Some(n) => {
                    rr = true;
                    n
                }
                None => strip_version(&String::from_utf8_lossy(raw_name)),
            }
        }
    };
    Some((
        IsoEntry {
            name,
            is_dir,
            lba,
            size: u64::from(size),
        },
        rr,
    ))
}

fn strip_version(name: &str) -> String {
    let base = name.split(';').next().unwrap_or(name);
    base.strip_suffix('.').unwrap_or(base).to_string()
}

/// Liest den Rock-Ridge-Alternativnamen (`NM`) aus dem System Use Area.
fn rock_ridge_name(mut su: &[u8]) -> Option<String> {
    let mut name = Vec::new();
    let mut found = false;
    while su.len() >= 4 {
        let len = su[2] as usize;
        if len < 4 || len > su.len() {
            break;
        }
        if &su[0..2] == b"NM" && len >= 5 {
            let flags = su[4];
            // Bit 1/2: "." bzw. ".." – nicht relevant.
            if flags & 0x06 == 0 {
                name.extend_from_slice(&su[5..len]);
                found = true;
            }
            if flags & 0x01 == 0 && found {
                break;
            }
        }
        su = &su[len..];
    }
    found.then(|| String::from_utf8_lossy(&name).into_owned())
}

/// Test-Helfer (auch für Integrationstests und den Selbsttest erreichbar).
#[doc(hidden)]
pub mod testutil {
    use super::SECTOR;
    use std::path::Path;

    /// Baut ein minimales ISO9660-Image: PVD, Root-Verzeichnis mit `BOOT/` und `README.TXT`,
    /// in `BOOT/` die Datei `VMLINUZ` (mit Rock-Ridge-Namen `vmlinuz`).
    pub fn build_test_iso(path: &Path, readme: &[u8], kernel: &[u8]) {
        const ROOT_LBA: u32 = 20;
        const BOOT_LBA: u32 = 21;
        const README_LBA: u32 = 22;
        const KERNEL_LBA: u32 = 23;

        fn record(name: &[u8], lba: u32, size: u32, dir: bool, su: &[u8]) -> Vec<u8> {
            let nlen = name.len();
            let pad = usize::from(nlen.is_multiple_of(2));
            let len = 33 + nlen + pad + su.len();
            let mut r = vec![0u8; len];
            r[0] = len as u8;
            r[2..6].copy_from_slice(&lba.to_le_bytes());
            r[6..10].copy_from_slice(&lba.to_be_bytes());
            r[10..14].copy_from_slice(&size.to_le_bytes());
            r[14..18].copy_from_slice(&size.to_be_bytes());
            r[25] = if dir { 2 } else { 0 };
            r[32] = nlen as u8;
            r[33..33 + nlen].copy_from_slice(name);
            r[33 + nlen + pad..].copy_from_slice(su);
            r
        }
        fn nm(name: &str) -> Vec<u8> {
            let mut v = vec![b'N', b'M', (5 + name.len()) as u8, 1, 0];
            v.extend_from_slice(name.as_bytes());
            v
        }

        let total_sectors = KERNEL_LBA as usize + 1 + kernel.len() / SECTOR as usize + 1;
        let mut img = vec![0u8; total_sectors * SECTOR as usize];
        let sec = |n: u32| n as usize * SECTOR as usize;

        // PVD
        let pvd = sec(16);
        img[pvd] = 1;
        img[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
        img[pvd + 6] = 1;
        let root_rec = record(&[0], ROOT_LBA, SECTOR as u32, true, &[]);
        img[pvd + 156..pvd + 156 + 34].copy_from_slice(&root_rec);
        // Terminator
        let term = sec(17);
        img[term] = 255;
        img[term + 1..term + 6].copy_from_slice(b"CD001");

        // Root-Verzeichnis
        let mut root = Vec::new();
        root.extend(record(&[0], ROOT_LBA, SECTOR as u32, true, &[]));
        root.extend(record(&[1], ROOT_LBA, SECTOR as u32, true, &[]));
        root.extend(record(b"BOOT", BOOT_LBA, SECTOR as u32, true, &nm("boot")));
        root.extend(record(
            b"README.TXT;1",
            README_LBA,
            readme.len() as u32,
            false,
            &nm("readme.txt"),
        ));
        img[sec(ROOT_LBA)..sec(ROOT_LBA) + root.len()].copy_from_slice(&root);

        // BOOT/
        let mut boot = Vec::new();
        boot.extend(record(&[0], BOOT_LBA, SECTOR as u32, true, &[]));
        boot.extend(record(&[1], ROOT_LBA, SECTOR as u32, true, &[]));
        boot.extend(record(
            b"VMLINUZ.;1",
            KERNEL_LBA,
            kernel.len() as u32,
            false,
            &nm("vmlinuz"),
        ));
        img[sec(BOOT_LBA)..sec(BOOT_LBA) + boot.len()].copy_from_slice(&boot);

        img[sec(README_LBA)..sec(README_LBA) + readme.len()].copy_from_slice(readme);
        img[sec(KERNEL_LBA)..sec(KERNEL_LBA) + kernel.len()].copy_from_slice(kernel);
        std::fs::write(path, img).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::build_test_iso;
    use super::*;

    #[test]
    fn reads_tree_and_rock_ridge_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.iso");
        let kernel: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        build_test_iso(&path, b"hallo iso", &kernel);

        let img = IsoImage::open(&path).unwrap();
        let root = img.read_dir(img.root()).unwrap();
        let names: Vec<_> = root.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["boot", "readme.txt"]);

        let k = img
            .lookup(&["BOOT".into(), "VmLinuz".into()])
            .unwrap()
            .unwrap();
        assert!(!k.is_dir);
        assert_eq!(k.size, 5000);
        let raw = std::fs::read(&path).unwrap();
        assert_eq!(
            &raw[k.offset() as usize..k.offset() as usize + 5000],
            &kernel[..]
        );

        assert!(img.lookup(&["nope".into()]).unwrap().is_none());
        assert!(
            img.lookup(&["readme.txt".into(), "x".into()])
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rejects_non_iso() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.iso");
        std::fs::write(&path, vec![0u8; 40 * 2048]).unwrap();
        assert!(IsoImage::open(&path).is_err());
    }

    #[test]
    fn strip_version_suffix() {
        assert_eq!(strip_version("VMLINUZ.;1"), "VMLINUZ");
        assert_eq!(strip_version("README.TXT;1"), "README.TXT");
        assert_eq!(strip_version("isolinux"), "isolinux");
    }
}
