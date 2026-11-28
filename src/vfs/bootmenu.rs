//! Automatisches iPXE-Bootmenü für eingebundene Live-ISOs.
//!
//! Fehlt das iPXE-Skript (z. B. `boot.ipxe`) im Root-Verzeichnis, erzeugt tftp-NG es aus den
//! ISO-Mounts: Kernel und Initrd kommen per HTTP aus der ISO, das Live-Dateisystem lädt der
//! Client selbst nach. Eine echte Datei gleichen Namens hat immer Vorrang.

use std::fmt::Write as _;
use std::net::IpAddr;

use super::iso::{IsoEntry, IsoImage};

/// Einstellungen für das erzeugte Menü.
#[derive(Debug, Clone)]
pub struct BootMenu {
    /// Dateiname, unter dem das Menü angeboten wird (`dhcp.boot.ipxe_script`).
    pub script: String,
    pub http_port: u16,
}

/// Erkannte Live-Systeme. Bisher nur Debian-Live (`/live/vmlinuz*`, `/live/initrd*`,
/// `/live/*.squashfs`), wie es Debian, Kali, Butterbian und andere Ableger verwenden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveLayout {
    DebianLive {
        kernel: String,
        initrd: String,
        squashfs: String,
    },
}

/// Eingebundene ISOs (Name unter `/iso/`) mit erkanntem Layout.
pub type IsoLayouts = Vec<(String, Option<LiveLayout>)>;

/// Untersucht das Verzeichnis `live/` einer ISO.
pub fn detect(img: &IsoImage) -> Option<LiveLayout> {
    let live = img.lookup(&["live".to_string()]).ok()??;
    if !live.is_dir {
        return None;
    }
    let entries = img.read_dir(&live).ok()?;
    detect_debian_live(&entries)
}

fn detect_debian_live(entries: &[IsoEntry]) -> Option<LiveLayout> {
    let pick = |pred: &dyn Fn(&str) -> bool| {
        let mut names: Vec<&str> = entries
            .iter()
            .filter(|e| !e.is_dir && pred(&e.name.to_lowercase()))
            .map(|e| e.name.as_str())
            .collect();
        // Kürzester Name zuerst: `vmlinuz` vor `vmlinuz-6.12.0-amd64`.
        names.sort_by_key(|n| (n.len(), *n));
        names.first().map(|n| (*n).to_string())
    };
    Some(LiveLayout::DebianLive {
        kernel: pick(&|n| n.starts_with("vmlinuz"))?,
        initrd: pick(&|n| n.starts_with("initrd"))?,
        squashfs: pick(&|n| n.ends_with(".squashfs"))?,
    })
}

/// Baut das iPXE-Skript. `isos` = (Name unter `/iso/`, erkanntes Layout).
/// Bildschirmtexte bleiben ASCII, weil die iPXE-Konsole kein UTF-8 darstellt.
pub fn render(server: IpAddr, http_port: u16, isos: &[(String, Option<LiveLayout>)]) -> String {
    let host = match server {
        IpAddr::V6(v6) => format!("[{v6}]"),
        IpAddr::V4(v4) => v4.to_string(),
    };
    let bootable: Vec<(&String, &LiveLayout)> = isos
        .iter()
        .filter_map(|(name, layout)| layout.as_ref().map(|l| (name, l)))
        .collect();

    let mut s = String::from(crate::tr!(
        "#!ipxe\n# Von tftp-NG automatisch erzeugt (keine eigene Datei im Root-Verzeichnis).\n",
        "#!ipxe\n# Generated automatically by tftp-NG (no custom file in the root directory).\n"
    ));
    for (name, layout) in isos {
        if layout.is_none() {
            s.push_str(&crate::trf!(
                "# {name}: kein unterstütztes Live-System erkannt\n",
                "# {name}: no supported live system detected\n"
            ));
        }
    }
    let _ = writeln!(s, "set base http://{host}:{http_port}/iso\n");
    if bootable.is_empty() {
        s.push_str(crate::tr!(
            "echo Keine bootbare Live-ISO eingebunden.\nshell\n",
            "echo No bootable live ISO mounted.\nshell\n"
        ));
        return s;
    }
    s.push_str(":menu\nmenu tftp-NG\n");
    for (i, (name, _)) in bootable.iter().enumerate() {
        let _ = writeln!(s, "item iso{i} {name}");
    }
    s.push_str(crate::tr!(
        "item --gap\nitem shell iPXE-Shell\n",
        "item --gap\nitem shell iPXE shell\n"
    ));
    s.push_str("choose --default iso0 --timeout 10000 target || goto shell\ngoto ${target}\n");
    for (i, (name, layout)) in bootable.iter().enumerate() {
        let LiveLayout::DebianLive {
            kernel,
            initrd,
            squashfs,
        } = layout;
        let _ = write!(
            s,
            "\n:iso{i}\n\
             kernel ${{base}}/{name}/live/{kernel} initrd={initrd} boot=live components \
             fetch=${{base}}/{name}/live/{squashfs} || goto failed\n\
             initrd --name {initrd} ${{base}}/{name}/live/{initrd} || goto failed\n\
             boot || goto failed\n"
        );
    }
    s.push_str(crate::tr!(
        "\n:failed\necho Booten fehlgeschlagen.\nprompt Taste druecken fuer das Menue ...\ngoto menu\n",
        "\n:failed\necho Boot failed.\nprompt Press any key for the menu ...\ngoto menu\n"
    ));
    s.push_str("\n:shell\nshell\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> IsoEntry {
        IsoEntry {
            name: name.into(),
            is_dir: false,
            lba: 0,
            size: 1,
        }
    }

    #[test]
    fn debian_live_layout_detected() {
        let entries = [
            file("filesystem.packages"),
            file("filesystem.squashfs"),
            file("initrd.img-6.12.0-amd64"),
            file("initrd.img"),
            file("vmlinuz-6.12.0-amd64"),
            file("vmlinuz"),
        ];
        assert_eq!(
            detect_debian_live(&entries),
            Some(LiveLayout::DebianLive {
                kernel: "vmlinuz".into(),
                initrd: "initrd.img".into(),
                squashfs: "filesystem.squashfs".into(),
            })
        );
        assert_eq!(
            detect_debian_live(&entries[..2]),
            None,
            "ohne Kernel nicht bootfähig"
        );
    }

    #[test]
    fn menu_script_boots_live_iso() {
        let layout = LiveLayout::DebianLive {
            kernel: "vmlinuz".into(),
            initrd: "initrd.img".into(),
            squashfs: "filesystem.squashfs".into(),
        };
        let s = render(
            "192.168.178.80".parse().unwrap(),
            8080,
            &[
                ("debian-live".into(), Some(layout)),
                ("windows".into(), None),
            ],
        );
        assert!(s.starts_with("#!ipxe\n"));
        assert!(s.contains("set base http://192.168.178.80:8080/iso\n"));
        assert!(s.contains("item iso0 debian-live\n"));
        assert!(s.contains("# windows: kein unterstütztes Live-System erkannt"));
        assert!(s.contains(
            "kernel ${base}/debian-live/live/vmlinuz initrd=initrd.img boot=live components \
             fetch=${base}/debian-live/live/filesystem.squashfs || goto failed\n"
        ));
        assert!(s.contains("initrd --name initrd.img ${base}/debian-live/live/initrd.img"));
        assert!(!s.contains("item iso1"));
    }

    #[test]
    fn menu_without_bootable_iso_opens_shell() {
        let s = render("10.0.0.1".parse().unwrap(), 80, &[("x".into(), None)]);
        assert!(s.contains("Keine bootbare Live-ISO") && s.ends_with("shell\n"));
    }
}
