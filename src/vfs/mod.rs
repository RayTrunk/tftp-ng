//! Virtuelles Dateisystem für TFTP und HTTP.
//!
//! Auflösungsreihenfolge für eine angefragte Datei:
//! 1. Pfad bereinigen (Traversal-, Laufwerks-, Stream- und Gerätenamen-Schutz)
//! 2. `/iso/<name>/…` → Inhalt eines eingebundenen ISO-Images (read-only)
//! 3. Datei im Root-Verzeichnis (bei Bedarf case-insensitive gesucht)
//! 4. Fehlt sie und passt eine Template-Regel → Template im Speicher rendern
//! 5. Fehlt das iPXE-Skript → Bootmenü für eingebundene Live-ISOs erzeugen ([`bootmenu`])
//!
//! Uploads werden ausschließlich über [`resolve_upload`] in das Write-Jail aufgelöst.

pub mod bootmenu;
pub mod iso;
pub mod template;

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Cursor, SeekFrom};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt};

use crate::config::TemplateRule;
use crate::net::MacAddr;
use iso::{IsoEntry, IsoImage};

/// Obergrenze für Template-Dateien (werden komplett in den Speicher geladen).
const MAX_TEMPLATE_SIZE: u64 = 4 * 1024 * 1024;

#[derive(Debug)]
pub enum VfsError {
    NotFound,
    /// Zugriff verweigert; enthält den Grund für das Log.
    Denied(&'static str),
    AlreadyExists,
    Io(io::Error),
}

impl fmt::Display for VfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str(crate::tr!("Datei nicht gefunden", "File not found")),
            Self::Denied(why) => f.write_str(&crate::trf!(
                "Zugriff verweigert ({why})",
                "Access denied ({why})"
            )),
            Self::AlreadyExists => {
                f.write_str(crate::tr!("Datei existiert bereits", "File already exists"))
            }
            Self::Io(e) => f.write_str(&crate::trf!("E/A-Fehler: {e}", "I/O error: {e}")),
        }
    }
}

impl std::error::Error for VfsError {}

impl From<io::Error> for VfsError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::PermissionDenied => {
                Self::Denied(crate::tr!("Dateisystem-Rechte", "file system permissions"))
            }
            _ => Self::Io(e),
        }
    }
}

/// Angaben über den anfragenden Client (für Template-Platzhalter).
#[derive(Debug, Clone)]
pub struct ClientInfo {
    pub client_ip: IpAddr,
    pub server_ip: IpAddr,
    pub mac: Option<MacAddr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentKind {
    File,
    Iso,
    Template,
}

#[derive(Debug, Clone)]
enum Source {
    File(PathBuf),
    Slice { path: PathBuf, offset: u64 },
    Memory(Arc<[u8]>),
}

/// Auslieferbarer Dateiinhalt mit bekannter Länge.
#[derive(Debug, Clone)]
pub struct Content {
    source: Source,
    pub len: u64,
    pub kind: ContentKind,
    pub modified: Option<SystemTime>,
}

pub type BoxReader = Box<dyn AsyncRead + Send + Unpin>;

impl Content {
    pub fn memory(data: Vec<u8>, kind: ContentKind) -> Self {
        Self {
            len: data.len() as u64,
            source: Source::Memory(data.into()),
            kind,
            modified: Some(SystemTime::now()),
        }
    }

    /// Öffnet den Inhalt ab Byte `start` bis zum Ende.
    pub async fn open(&self, start: u64) -> io::Result<BoxReader> {
        let start = start.min(self.len);
        let remaining = self.len - start;
        match &self.source {
            Source::File(path) => {
                let mut f = tokio::fs::File::open(path).await?;
                if start > 0 {
                    f.seek(SeekFrom::Start(start)).await?;
                }
                Ok(Box::new(f.take(remaining)))
            }
            Source::Slice { path, offset } => {
                let mut f = tokio::fs::File::open(path).await?;
                f.seek(SeekFrom::Start(offset + start)).await?;
                Ok(Box::new(f.take(remaining)))
            }
            Source::Memory(data) => {
                let mut c = Cursor::new(data.clone());
                c.set_position(start);
                Ok(Box::new(c))
            }
        }
    }

    /// Liest den gesamten Inhalt (nur für kleine Dateien gedacht, z. B. netascii).
    pub async fn read_all(&self, limit: u64) -> io::Result<Vec<u8>> {
        if self.len > limit {
            return Err(io::Error::other(crate::trf!(
                "Datei größer als {limit} Bytes",
                "File larger than {limit} bytes"
            )));
        }
        let mut out = Vec::with_capacity(self.len as usize);
        self.open(0).await?.read_to_end(&mut out).await?;
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Debug)]
pub enum Entry {
    File(Content),
    Dir(Vec<DirEntry>),
}

#[derive(Debug)]
pub struct Vfs {
    root: PathBuf,
    root_canon: PathBuf,
    isos: BTreeMap<String, Arc<IsoImage>>,
    templates: Vec<TemplateRule>,
    boot_menu: Option<(bootmenu::BootMenu, bootmenu::IsoLayouts)>,
}

impl Vfs {
    /// Erstellt das VFS. ISO-Images, die sich nicht öffnen lassen, werden übersprungen;
    /// die zugehörigen Meldungen werden als Warnungen zurückgegeben.
    pub fn new(
        root: &Path,
        iso_paths: &[PathBuf],
        templates: Vec<TemplateRule>,
    ) -> io::Result<(Self, Vec<String>)> {
        let root_canon = root.canonicalize().map_err(|e| {
            io::Error::new(
                e.kind(),
                crate::trf!(
                    "Root-Verzeichnis {}: {e}",
                    "Root directory {}: {e}",
                    root.display()
                ),
            )
        })?;
        let mut warnings = Vec::new();
        let mut isos = BTreeMap::new();
        for path in iso_paths {
            let path = if path.is_absolute() {
                path.clone()
            } else {
                root.join(path)
            };
            let name = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            match IsoImage::open(&path) {
                Ok(img) => {
                    isos.insert(name, Arc::new(img));
                }
                Err(e) => warnings.push(crate::trf!(
                    "ISO {} nicht eingebunden: {e}",
                    "ISO {} not mounted: {e}",
                    path.display()
                )),
            }
        }
        Ok((
            Self {
                root: root.to_path_buf(),
                root_canon,
                isos,
                templates,
                boot_menu: None,
            },
            warnings,
        ))
    }

    /// Bietet unter `menu.script` ein erzeugtes iPXE-Bootmenü an, solange keine echte Datei
    /// dieses Namens existiert. Liefert die bootfähig erkannten ISOs zurück.
    pub fn enable_boot_menu(&mut self, menu: bootmenu::BootMenu) -> Vec<String> {
        let isos: Vec<_> = self
            .isos
            .iter()
            .map(|(name, img)| (name.clone(), bootmenu::detect(img)))
            .collect();
        let bootable = isos
            .iter()
            .filter(|(_, l)| l.is_some())
            .map(|(n, _)| n.clone())
            .collect();
        self.boot_menu = Some((menu, isos));
        bootable
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Namen der eingebundenen ISOs (erreichbar unter `/iso/<name>/`).
    pub fn iso_names(&self) -> Vec<String> {
        self.isos.keys().cloned().collect()
    }

    pub fn lookup(&self, request: &str, client: &ClientInfo) -> Result<Entry, VfsError> {
        let parts = sanitize(request)?;

        if let Some(first) = parts.first()
            && first.eq_ignore_ascii_case("iso")
            && !self.isos.is_empty()
        {
            if parts.len() == 1 {
                let mut list = Vec::new();
                for (name, img) in &self.isos {
                    list.push(DirEntry {
                        name: name.clone(),
                        is_dir: true,
                        size: 0,
                        modified: None,
                    });
                    let meta = std::fs::metadata(img.path()).ok();
                    list.push(DirEntry {
                        name: format!("{name}.iso"),
                        is_dir: false,
                        size: meta.as_ref().map_or(0, std::fs::Metadata::len),
                        modified: meta.and_then(|m| m.modified().ok()),
                    });
                }
                return Ok(Entry::Dir(list));
            }
            let wanted = parts[1].to_lowercase();
            if let Some(img) = self.isos.get(&wanted) {
                return iso_lookup(img, &parts[2..]);
            }
            // `/iso/<name>.iso` = das ganze Image (Ubuntu lädt es per `url=` in den RAM).
            if parts.len() == 2
                && let Some(img) = wanted.strip_suffix(".iso").and_then(|n| self.isos.get(n))
            {
                let meta = std::fs::metadata(img.path())?;
                return Ok(Entry::File(Content {
                    source: Source::Slice {
                        path: img.path().to_path_buf(),
                        offset: 0,
                    },
                    len: meta.len(),
                    kind: ContentKind::Iso,
                    modified: meta.modified().ok(),
                }));
            }
        }

        match self.find_real(&parts)? {
            Some(path) => {
                let meta = std::fs::metadata(&path)?;
                if meta.is_dir() {
                    let mut list = list_dir(&path)?;
                    // Virtuelles `iso/` im Root anzeigen, sofern kein echter Ordner so heißt.
                    if parts.is_empty()
                        && !self.isos.is_empty()
                        && !list.iter().any(|e| e.name.eq_ignore_ascii_case("iso"))
                    {
                        list.insert(
                            0,
                            DirEntry {
                                name: "iso".into(),
                                is_dir: true,
                                size: 0,
                                modified: None,
                            },
                        );
                    }
                    Ok(Entry::Dir(list))
                } else {
                    Ok(Entry::File(Content {
                        source: Source::File(path),
                        len: meta.len(),
                        kind: ContentKind::File,
                        modified: meta.modified().ok(),
                    }))
                }
            }
            None => match self.render_template(&parts, client) {
                Err(VfsError::NotFound) => self
                    .render_boot_menu(&parts, client)
                    .map(Entry::File)
                    .ok_or(VfsError::NotFound),
                other => other.map(Entry::File),
            },
        }
    }

    /// Wie [`lookup`](Self::lookup), Verzeichnisse gelten aber als "nicht gefunden".
    pub fn lookup_file(&self, request: &str, client: &ClientInfo) -> Result<Content, VfsError> {
        match self.lookup(request, client)? {
            Entry::File(c) => Ok(c),
            Entry::Dir(_) => Err(VfsError::NotFound),
        }
    }

    /// Sucht den Pfad im Root – zuerst exakt, dann ohne Beachtung der Groß-/Kleinschreibung
    /// (PXE-Clients fragen z. B. `pxelinux.cfg/01-AA-BB-…` in beliebiger Schreibweise an).
    fn find_real(&self, parts: &[String]) -> Result<Option<PathBuf>, VfsError> {
        let mut cur = self.root_canon.clone();
        for part in parts {
            let exact = cur.join(part);
            if exact.exists() {
                cur = exact;
                continue;
            }
            let wanted = part.to_lowercase();
            let Ok(rd) = std::fs::read_dir(&cur) else {
                return Ok(None);
            };
            match rd
                .filter_map(Result::ok)
                .find(|e| e.file_name().to_string_lossy().to_lowercase() == wanted)
            {
                Some(e) => cur = e.path(),
                None => return Ok(None),
            }
        }
        // Symlinks/Junctions dürfen nicht aus dem Root herausführen.
        let canon = cur.canonicalize()?;
        if !canon.starts_with(&self.root_canon) {
            return Err(VfsError::Denied(crate::tr!(
                "Pfad verlässt das Root-Verzeichnis",
                "path escapes the root directory"
            )));
        }
        Ok(Some(canon))
    }

    fn render_boot_menu(&self, parts: &[String], client: &ClientInfo) -> Option<Content> {
        let (menu, isos) = self.boot_menu.as_ref()?;
        // Hilfsdateien für Windows-Setup von der Freigabe (siehe `bootmenu::winpe_file`).
        if let ([dir, file], Some(share)) = (parts, &menu.windows_share)
            && dir.eq_ignore_ascii_case(bootmenu::WINPE_DIR)
        {
            let text = bootmenu::winpe_file(file, share)?;
            return Some(Content::memory(text.into_bytes(), ContentKind::Template));
        }
        let [name] = parts else { return None };
        if !name.eq_ignore_ascii_case(&menu.script) || isos.is_empty() {
            return None;
        }
        tracing::info!(target: "core", "{}", crate::trf!(
            "{name} fehlt im Root-Verzeichnis – Bootmenü für eingebundene ISOs erzeugt",
            "{name} missing in root directory – boot menu generated for mounted ISOs"
        ));
        // wimboot (für Windows-ISOs) kann der Nutzer auch nachträglich ins Root legen.
        let wimboot = matches!(
            self.find_real(&[bootmenu::WIMBOOT.to_string()]),
            Ok(Some(_))
        );
        let script = bootmenu::render(
            client.server_ip,
            menu.http_port,
            isos,
            wimboot,
            menu.windows_share.as_deref(),
        );
        Some(Content::memory(script.into_bytes(), ContentKind::Template))
    }

    fn render_template(&self, parts: &[String], client: &ClientInfo) -> Result<Content, VfsError> {
        let Some(filename) = parts.last() else {
            return Err(VfsError::NotFound);
        };
        let Some(rule) = self
            .templates
            .iter()
            .find(|r| template::glob_match(&r.pattern, filename))
        else {
            return Err(VfsError::NotFound);
        };
        let tpl_parts = sanitize(&rule.template.to_string_lossy())?;
        let Some(path) = self.find_real(&tpl_parts)? else {
            tracing::warn!(target: "core", "{}", crate::trf!(
                "Template {} für Regel '{}' fehlt",
                "Template {} for rule '{}' is missing",
                rule.template.display(),
                rule.pattern
            ));
            return Err(VfsError::NotFound);
        };
        let meta = std::fs::metadata(&path)?;
        if !meta.is_file() || meta.len() > MAX_TEMPLATE_SIZE {
            return Err(VfsError::Denied(crate::tr!(
                "Template ist keine Datei oder zu groß",
                "template is not a file or too large"
            )));
        }
        let raw = std::fs::read(&path)?;
        let vars = template::Vars {
            client_ip: client.client_ip,
            server_ip: client.server_ip,
            mac: client.mac.or_else(|| template::extract_mac(filename)),
            filename: filename.clone(),
        };
        let mac = vars
            .mac
            .map(|m| m.to_string())
            .unwrap_or_else(|| crate::tr!("unbekannt", "unknown").into());
        tracing::info!(
            target: "core",
            "{}",
            crate::trf!(
                "Template {} → {} gerendert (MAC {})",
                "Template {} → {} rendered (MAC {})",
                rule.template.display(),
                filename,
                mac
            )
        );
        Ok(Content::memory(
            template::render(&raw, &vars),
            ContentKind::Template,
        ))
    }
}

fn iso_lookup(img: &IsoImage, parts: &[String]) -> Result<Entry, VfsError> {
    let entry: IsoEntry = img.lookup(parts)?.ok_or(VfsError::NotFound)?;
    if entry.is_dir {
        let list = img
            .read_dir(&entry)?
            .iter()
            .map(|e| DirEntry {
                name: e.name.clone(),
                is_dir: e.is_dir,
                size: e.size,
                modified: None,
            })
            .collect();
        return Ok(Entry::Dir(list));
    }
    Ok(Entry::File(Content {
        source: Source::Slice {
            path: img.path().to_path_buf(),
            offset: entry.offset(),
        },
        len: entry.size,
        kind: ContentKind::Iso,
        modified: None,
    }))
}

fn list_dir(path: &Path) -> io::Result<Vec<DirEntry>> {
    let mut list: Vec<DirEntry> = std::fs::read_dir(path)?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some(DirEntry {
                name: e.file_name().to_string_lossy().into_owned(),
                is_dir: meta.is_dir(),
                size: meta.len(),
                modified: meta.modified().ok(),
            })
        })
        .collect();
    list.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(list)
}

/// Unter Windows reservierte Gerätenamen – das Öffnen von z. B. `CON` würde die Konsole lesen.
const RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM0", "COM1", "COM2", "COM3", "COM4",
    "COM5", "COM6", "COM7", "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6",
    "LPT7", "LPT8", "LPT9", "COM¹", "COM²", "COM³", "LPT¹", "LPT²", "LPT³",
];

/// Zerlegt einen Client-Pfad in sichere Komponenten.
///
/// Akzeptiert `/` und `\` als Trenner, ignoriert führende Trenner und `.`, lehnt `..`,
/// Laufwerksangaben/NTFS-Streams (`:`), Steuerzeichen und Windows-Gerätenamen ab.
pub fn sanitize(request: &str) -> Result<Vec<String>, VfsError> {
    let mut parts = Vec::new();
    for seg in request.split(['/', '\\']) {
        match seg {
            "" | "." => continue,
            ".." => {
                return Err(VfsError::Denied(crate::tr!(
                    "Path-Traversal ('..')",
                    "path traversal ('..')"
                )));
            }
            s => {
                if s.chars().any(|c| c.is_control() || c == ':') {
                    return Err(VfsError::Denied(crate::tr!(
                        "unzulässiges Zeichen im Pfad",
                        "invalid character in path"
                    )));
                }
                // Windows entfernt nachgestellte Punkte/Leerzeichen – "..." oder ". ." wäre sonst "..".
                let trimmed = s.trim_end_matches(['.', ' ']);
                if trimmed.is_empty() {
                    return Err(VfsError::Denied(crate::tr!(
                        "ungültiger Pfadbestandteil",
                        "invalid path component"
                    )));
                }
                let stem = trimmed
                    .split('.')
                    .next()
                    .unwrap_or(trimmed)
                    .trim_end()
                    .to_ascii_uppercase();
                if RESERVED_NAMES.contains(&stem.as_str()) {
                    return Err(VfsError::Denied(crate::tr!(
                        "reservierter Gerätename",
                        "reserved device name"
                    )));
                }
                parts.push(s.to_string());
            }
        }
    }
    Ok(parts)
}

/// Löst ein Upload-Ziel innerhalb des Write-Jails auf und legt Zwischenverzeichnisse an.
///
/// Dateien im Root-Verzeichnis können so niemals überschrieben werden – egal, welchen
/// Pfad der Client angibt, das Ziel liegt immer unterhalb von `upload_dir`.
pub fn resolve_upload(
    upload_dir: &Path,
    request: &str,
    allow_overwrite: bool,
) -> Result<PathBuf, VfsError> {
    let parts = sanitize(request)?;
    let no_name = || VfsError::Denied(crate::tr!("kein Dateiname", "no file name"));
    if parts.is_empty() {
        return Err(no_name());
    }
    std::fs::create_dir_all(upload_dir)?;
    let jail = upload_dir.canonicalize()?;
    let mut target = jail.clone();
    for p in &parts {
        target.push(p);
    }
    let parent = target.parent().ok_or_else(no_name)?;
    std::fs::create_dir_all(parent)?;
    if !parent.canonicalize()?.starts_with(&jail) {
        return Err(VfsError::Denied(crate::tr!(
            "Pfad verlässt das Upload-Verzeichnis",
            "path escapes the upload directory"
        )));
    }
    match std::fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_dir() || meta.file_type().is_symlink() => {
            Err(VfsError::Denied(crate::tr!(
                "Ziel ist ein Verzeichnis oder Link",
                "target is a directory or link"
            )))
        }
        Ok(_) if !allow_overwrite => Err(VfsError::AlreadyExists),
        _ => Ok(target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> ClientInfo {
        ClientInfo {
            client_ip: "10.0.0.9".parse().unwrap(),
            server_ip: "10.0.0.1".parse().unwrap(),
            mac: None,
        }
    }

    fn setup() -> (tempfile::TempDir, Vfs) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("pxelinux.cfg")).unwrap();
        std::fs::create_dir_all(root.join("templates")).unwrap();
        std::fs::write(root.join("pxelinux.0"), b"PXE").unwrap();
        std::fs::write(root.join("pxelinux.cfg/Default"), b"menu").unwrap();
        std::fs::write(
            root.join("templates/default.cfg"),
            b"ip={{CLIENT_IP}} mac={{CLIENT_MAC_RAW}}",
        )
        .unwrap();
        std::fs::write(dir.path().join("secret.txt"), b"geheim").unwrap();
        let rules = vec![TemplateRule {
            pattern: "*.cfg".into(),
            template: "templates/default.cfg".into(),
        }];
        let (vfs, warnings) = Vfs::new(&root, &[], rules).unwrap();
        assert!(warnings.is_empty());
        (dir, vfs)
    }

    #[test]
    fn sanitize_rejects_traversal_and_devices() {
        for bad in [
            "../secret.txt",
            "..\\secret.txt",
            "a/../../x",
            "C:\\Windows\\win.ini",
            "file.txt:stream",
            "CON",
            "nul.txt",
            "com¹",
            "LPT³.log",
            "...",
            "a/. ./b",
            "a\0b",
        ] {
            assert!(
                matches!(sanitize(bad), Err(VfsError::Denied(_))),
                "{bad:?} hätte abgelehnt werden müssen"
            );
        }
        assert_eq!(
            sanitize("/boot//./x86\\pxelinux.0").unwrap(),
            vec!["boot", "x86", "pxelinux.0"]
        );
        assert_eq!(sanitize("console.log").unwrap(), vec!["console.log"]);
    }

    #[tokio::test]
    async fn serves_files_case_insensitively() {
        let (_d, vfs) = setup();
        let c = vfs.lookup_file("/PXELINUX.0", &client()).unwrap();
        assert_eq!(c.read_all(1024).await.unwrap(), b"PXE");
        let c = vfs.lookup_file("pxelinux.cfg/default", &client()).unwrap();
        assert_eq!(c.read_all(1024).await.unwrap(), b"menu");
    }

    #[test]
    fn traversal_outside_root_is_denied() {
        let (_d, vfs) = setup();
        assert!(matches!(
            vfs.lookup("../secret.txt", &client()),
            Err(VfsError::Denied(_))
        ));
        assert!(matches!(
            vfs.lookup("/secret.txt", &client()),
            Err(VfsError::NotFound)
        ));
    }

    #[tokio::test]
    async fn missing_cfg_falls_back_to_template() {
        let (_d, vfs) = setup();
        let c = vfs.lookup_file("001122AABBCC.cfg", &client()).unwrap();
        assert_eq!(c.kind, ContentKind::Template);
        assert_eq!(
            c.read_all(1024).await.unwrap(),
            b"ip=10.0.0.9 mac=001122aabbcc"
        );
        assert!(matches!(
            vfs.lookup("missing.bin", &client()),
            Err(VfsError::NotFound)
        ));
    }

    #[tokio::test]
    async fn open_with_offset() {
        let c = Content::memory(b"0123456789".to_vec(), ContentKind::File);
        let mut out = String::new();
        c.open(7)
            .await
            .unwrap()
            .read_to_string(&mut out)
            .await
            .unwrap();
        assert_eq!(out, "789");
    }

    #[test]
    fn upload_jail() {
        let dir = tempfile::tempdir().unwrap();
        let up = dir.path().join("root").join("uploads");
        let t = resolve_upload(&up, "/sub/dir/fw.bin", false).unwrap();
        assert!(t.starts_with(up.canonicalize().unwrap()));
        assert!(t.ends_with("sub/dir/fw.bin"));

        std::fs::write(&t, b"x").unwrap();
        assert!(matches!(
            resolve_upload(&up, "sub/dir/fw.bin", false),
            Err(VfsError::AlreadyExists)
        ));
        assert!(resolve_upload(&up, "sub/dir/fw.bin", true).is_ok());
        assert!(matches!(
            resolve_upload(&up, "../../evil", true),
            Err(VfsError::Denied(_))
        ));
        assert!(matches!(
            resolve_upload(&up, "/", true),
            Err(VfsError::Denied(_))
        ));
    }
}
