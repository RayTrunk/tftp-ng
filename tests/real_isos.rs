//! Manuelle Gegenprobe der Bootmenü-Erkennung mit echten ISO-Images:
//!
//! ```text
//! TFTP_NG_ISO_DIR=/pfad/zu/isos cargo test --test real_isos -- --ignored --nocapture
//! ```
//!
//! Gibt für jede ISO das erkannte Layout aus. Läuft nicht im normalen `cargo test`.

use tftp_ng::vfs::bootmenu;
use tftp_ng::vfs::iso::IsoImage;

#[test]
#[ignore = "braucht echte ISOs in TFTP_NG_ISO_DIR"]
fn detect_layouts_of_real_isos() {
    let dir = std::env::var("TFTP_NG_ISO_DIR").expect("TFTP_NG_ISO_DIR setzen");
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("iso")))
        .collect();
    paths.sort();
    for p in paths {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        match IsoImage::open(&p) {
            Ok(img) => match bootmenu::detect(&img) {
                Some(layout) => println!("{name}\n    {layout:?}"),
                None => {
                    println!("{name}\n    -");
                    if std::env::var_os("TFTP_NG_ISO_TREE").is_some() {
                        print_tree(&img, img.root(), 1);
                    }
                }
            },
            Err(e) => println!("{name}\n    Fehler: {e}"),
        }
    }
}

/// Mit `TFTP_NG_ISO_TREE=1`: die oberen drei Ebenen nicht erkannter ISOs.
fn print_tree(img: &IsoImage, dir: &tftp_ng::vfs::iso::IsoEntry, depth: usize) {
    let Ok(entries) = img.read_dir(dir) else {
        return;
    };
    for e in entries.iter().take(25) {
        let kind = if e.is_dir { "/" } else { "" };
        println!("{}{}{kind}", "    ".repeat(depth + 1), e.name);
        if e.is_dir && depth < 3 {
            print_tree(img, e, depth + 1);
        }
    }
}
