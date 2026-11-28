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
    /// UDF (z. B. Windows-ISOs, deren ISO9660-Teil nur eine README enthält).
    /// `part_start` = erster Sektor der Partition; alle `lba` in `IsoEntry` sind absolut.
    Udf {
        part_start: u32,
    },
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
        // Rock Ridge liefert die vollständigen POSIX-Namen. Ohne RR hat UDF Vorrang (bei
        // Windows-ISOs steht nur dort der eigentliche Inhalt), danach Joliet vor den kurzen
        // 8.3-Namen der reinen ISO9660-Ebene.
        let (_, has_rr) = img.read_dir_raw(&img.root)?;
        if !has_rr {
            if let Some((root, part_start)) = udf_open(&mut f)? {
                img.root = root;
                img.mode = NameMode::Udf { part_start };
            } else if let Some(jroot) = joliet_root {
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

        if let NameMode::Udf { part_start } = self.mode {
            return Ok((udf_read_dir(&mut f, part_start, &data)?, false));
        }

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
        NameMode::Iso | NameMode::Udf { .. } => {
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

// --- UDF (ECMA-167 / OSTA UDF), nur so viel, wie für Windows- und WinPE-ISOs nötig ist ---

/// Tag-Kennungen der UDF-Deskriptoren.
const UDF_AVDP: u16 = 2;
const UDF_PARTITION: u16 = 5;
const UDF_LOGICAL_VOLUME: u16 = 6;
const UDF_TERMINATOR: u16 = 8;
const UDF_FILE_SET: u16 = 256;
const UDF_FILE_ID: u16 = 257;
const UDF_FILE_ENTRY: u16 = 261;
const UDF_EXT_FILE_ENTRY: u16 = 266;

fn le16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2)
        .map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}

fn le32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_sector(f: &mut File, lba: u64) -> io::Result<Vec<u8>> {
    let mut s = vec![0u8; SECTOR as usize];
    f.seek(SeekFrom::Start(lba * SECTOR))?;
    f.read_exact(&mut s)?;
    Ok(s)
}

/// Sucht ein UDF-Dateisystem. Liefert das Root-Verzeichnis und den Partitionsstart,
/// `None` wenn das Image kein (unterstütztes) UDF enthält.
fn udf_open(f: &mut File) -> io::Result<Option<(IsoEntry, u32)>> {
    let Ok(avdp) = read_sector(f, 256) else {
        return Ok(None);
    };
    if le16(&avdp, 0) != UDF_AVDP || le32(&avdp, 12) != 256 {
        return Ok(None);
    }
    let vds_sectors = le32(&avdp, 16) / SECTOR as u32;
    let vds_loc = le32(&avdp, 20);
    let (mut part_start, mut fsd) = (None, None);
    for i in 0..vds_sectors.min(64) {
        let s = read_sector(f, u64::from(vds_loc) + u64::from(i))?;
        match le16(&s, 0) {
            UDF_PARTITION => part_start = Some(le32(&s, 188)),
            UDF_LOGICAL_VOLUME => {
                if le32(&s, 212) != SECTOR as u32 {
                    return Ok(None);
                }
                fsd = Some(le32(&s, 252));
            }
            UDF_TERMINATOR => break,
            _ => {}
        }
    }
    let (Some(part_start), Some(fsd)) = (part_start, fsd) else {
        return Ok(None);
    };
    let fsd = read_sector(f, u64::from(part_start) + u64::from(fsd))?;
    if le16(&fsd, 0) != UDF_FILE_SET {
        return Ok(None);
    }
    let root = udf_file_entry(f, part_start, le32(&fsd, 404), String::new())?;
    Ok(root.filter(|r| r.is_dir).map(|r| (r, part_start)))
}

/// Liest einen File Entry und bildet ihn auf einen zusammenhängenden Bereich im Image ab.
/// `None` für Einträge, die so nicht auslieferbar sind (Inline-Daten, verstreute Extents).
fn udf_file_entry(
    f: &mut File,
    part_start: u32,
    lbn: u32,
    name: String,
) -> io::Result<Option<IsoEntry>> {
    let s = read_sector(f, u64::from(part_start) + u64::from(lbn))?;
    let (ea_len_at, ad_base) = match le16(&s, 0) {
        UDF_FILE_ENTRY => (168, 176),
        UDF_EXT_FILE_ENTRY => (208, 216),
        _ => return Ok(None),
    };
    let is_dir = s[16 + 11] == 4;
    let ad_size = match le16(&s, 16 + 18) & 7 {
        0 => 8,  // short_ad
        1 => 16, // long_ad
        _ => return Ok(None),
    };
    let size = s
        .get(56..64)
        .map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap_or_default()));
    let start_ad = ad_base + le32(&s, ea_len_at) as usize;
    let Some(ads) = s.get(start_ad..start_ad + le32(&s, ea_len_at + 4) as usize) else {
        return Ok(None);
    };
    let mut first: Option<u64> = None;
    let mut end = 0u64;
    for ad in ads.chunks_exact(ad_size) {
        let raw = le32(ad, 0);
        let len = u64::from(raw & 0x3FFF_FFFF);
        if len == 0 {
            break;
        }
        if raw >> 30 != 0 {
            return Ok(None); // nicht aufgezeichnet oder Fortsetzungsblock
        }
        let pos = (u64::from(part_start) + u64::from(le32(ad, 4))) * SECTOR;
        match first {
            None => first = Some(pos),
            Some(_) if pos != end => return Ok(None),
            Some(_) => {}
        }
        end = pos + len;
    }
    let lba = first.map_or(Some(0), |p| u32::try_from(p / SECTOR).ok());
    Ok(lba.map(|lba| IsoEntry {
        name,
        is_dir,
        lba,
        size,
    }))
}

/// Parst die File Identifier Descriptors eines UDF-Verzeichnisses.
fn udf_read_dir(f: &mut File, part_start: u32, data: &[u8]) -> io::Result<Vec<IsoEntry>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(d) = data.get(pos..pos + 38)
        && le16(d, 0) == UDF_FILE_ID
    {
        let chars = d[18];
        let l_fi = d[19] as usize;
        let l_iu = le16(d, 36) as usize;
        let name_at = pos + 38 + l_iu;
        let raw = data.get(name_at..name_at + l_fi).unwrap_or_default();
        pos += (38 + l_iu + l_fi).div_ceil(4) * 4;
        // Bit 2 = gelöscht, Bit 3 = Elternverzeichnis.
        if chars & 0x0C != 0 {
            continue;
        }
        let name = udf_name(raw);
        if name.is_empty() {
            continue;
        }
        if let Some(e) = udf_file_entry(f, part_start, le32(d, 24), name)? {
            out.push(e);
        }
    }
    Ok(out)
}

/// OSTA-CS0-Namen: erstes Byte 8 = 8 Bit pro Zeichen, 16 = UTF-16BE.
fn udf_name(raw: &[u8]) -> String {
    match raw.split_first() {
        Some((8, rest)) => rest.iter().map(|&b| char::from(b)).collect(),
        Some((16, rest)) => {
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::new(),
    }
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

    /// ISO9660-Teil mit leerem Root (wie bei Windows-ISOs), Inhalt nur im UDF-Teil:
    /// `/bootmgr` (10 Byte) und `/SOURCES/boot.wim` (2148 Byte in zwei Extents, EFE).
    fn build_udf_iso(path: &Path) -> Vec<u8> {
        const PART: usize = 300;
        let sec = |n: usize| n * SECTOR as usize;
        let mut img = vec![0u8; sec(PART + 10)];
        let put16 = |img: &mut Vec<u8>, at: usize, v: u16| {
            img[at..at + 2].copy_from_slice(&v.to_le_bytes())
        };
        let put32 = |img: &mut Vec<u8>, at: usize, v: u32| {
            img[at..at + 4].copy_from_slice(&v.to_le_bytes())
        };

        // ISO9660: PVD mit leerem Root-Verzeichnis (Sektor 20) und Terminator.
        img[sec(16)] = 1;
        img[sec(16) + 1..sec(16) + 6].copy_from_slice(b"CD001");
        let r = sec(16) + 156;
        img[r] = 34;
        put32(&mut img, r + 2, 20);
        put32(&mut img, r + 10, SECTOR as u32);
        img[r + 25] = 2;
        img[r + 32] = 1;
        img[sec(17)] = 255;
        img[sec(17) + 1..sec(17) + 6].copy_from_slice(b"CD001");

        // UDF: AVDP → VDS (Sektor 32–34) → FSD (Partition-LBN 0).
        put16(&mut img, sec(256), UDF_AVDP);
        put32(&mut img, sec(256) + 12, 256);
        put32(&mut img, sec(256) + 16, 3 * SECTOR as u32);
        put32(&mut img, sec(256) + 20, 32);
        put16(&mut img, sec(32), UDF_PARTITION);
        put32(&mut img, sec(32) + 188, PART as u32);
        put16(&mut img, sec(33), UDF_LOGICAL_VOLUME);
        put32(&mut img, sec(33) + 212, SECTOR as u32);
        put32(&mut img, sec(33) + 252, 0);
        put16(&mut img, sec(34), UDF_TERMINATOR);
        put16(&mut img, sec(PART), UDF_FILE_SET);
        put32(&mut img, sec(PART) + 404, 1);

        // File Entry: Typ, Größe, short_ads (Partition-LBN, Länge).
        let fe =
            |img: &mut Vec<u8>, lbn: usize, ext: bool, dir: bool, size: u64, ads: &[(u32, u32)]| {
                let at = sec(PART + lbn);
                let (tag, ea, base) = if ext {
                    (UDF_EXT_FILE_ENTRY, 208, 216)
                } else {
                    (UDF_FILE_ENTRY, 168, 176)
                };
                img[at..at + 2].copy_from_slice(&tag.to_le_bytes());
                img[at + 16 + 11] = if dir { 4 } else { 5 };
                img[at + 56..at + 64].copy_from_slice(&size.to_le_bytes());
                img[at + ea + 4..at + ea + 8]
                    .copy_from_slice(&(ads.len() as u32 * 8).to_le_bytes());
                for (i, (pos, len)) in ads.iter().enumerate() {
                    let a = at + base + i * 8;
                    img[a..a + 4].copy_from_slice(&len.to_le_bytes());
                    img[a + 4..a + 8].copy_from_slice(&pos.to_le_bytes());
                }
            };
        let fid = |name: &[u8], chars: u8, icb: u32| {
            let mut d = vec![0u8; 38];
            d[0..2].copy_from_slice(&UDF_FILE_ID.to_le_bytes());
            d[18] = chars;
            d[19] = name.len() as u8;
            d[24..28].copy_from_slice(&icb.to_le_bytes());
            d.extend_from_slice(name);
            d.resize(d.len().div_ceil(4) * 4, 0);
            d
        };
        let utf16 = |s: &str| {
            let mut v = vec![16u8];
            for u in s.encode_utf16() {
                v.extend_from_slice(&u.to_be_bytes());
            }
            v
        };

        let mut root = fid(b"", 0x0A, 1);
        root.extend(fid(b"\x08SOURCES", 0x02, 3));
        root.extend(fid(b"\x08bootmgr", 0, 5));
        root.extend(fid(b"\x08deleted", 0x04, 5));
        fe(
            &mut img,
            1,
            false,
            true,
            root.len() as u64,
            &[(2, root.len() as u32)],
        );
        img[sec(PART + 2)..sec(PART + 2) + root.len()].copy_from_slice(&root);

        let mut sources = fid(b"", 0x0A, 1);
        sources.extend(fid(&utf16("boot.wim"), 0, 6));
        fe(
            &mut img,
            3,
            false,
            true,
            sources.len() as u64,
            &[(4, sources.len() as u32)],
        );
        img[sec(PART + 4)..sec(PART + 4) + sources.len()].copy_from_slice(&sources);

        fe(&mut img, 5, false, false, 10, &[(7, 10)]);
        img[sec(PART + 7)..sec(PART + 7) + 10].copy_from_slice(b"bootmgr!!!");
        fe(&mut img, 6, true, false, 2148, &[(8, 2048), (9, 100)]);
        let wim: Vec<u8> = (0..2148u32).map(|i| (i % 253) as u8).collect();
        img[sec(PART + 8)..sec(PART + 8) + 2148].copy_from_slice(&wim);

        std::fs::write(path, &img).unwrap();
        wim
    }

    #[test]
    fn reads_udf_when_iso9660_part_is_a_stub() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("win.iso");
        let wim = build_udf_iso(&path);

        let img = IsoImage::open(&path).unwrap();
        let names: Vec<_> = img
            .read_dir(img.root())
            .unwrap()
            .iter()
            .map(|e| (e.name.clone(), e.is_dir))
            .collect();
        assert_eq!(
            names,
            [
                ("SOURCES".to_string(), true),
                ("bootmgr".to_string(), false)
            ],
            "gelöschte Einträge und Elternverweis fehlen"
        );

        let raw = std::fs::read(&path).unwrap();
        let w = img
            .lookup(&["sources".into(), "BOOT.WIM".into()])
            .unwrap()
            .unwrap();
        assert_eq!(w.size, 2148);
        assert_eq!(
            &raw[w.offset() as usize..w.offset() as usize + 2148],
            &wim[..]
        );
        let b = img.lookup(&["bootmgr".into()]).unwrap().unwrap();
        assert_eq!(
            &raw[b.offset() as usize..b.offset() as usize + 10],
            b"bootmgr!!!"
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
