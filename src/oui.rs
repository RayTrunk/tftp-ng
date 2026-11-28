//! Hersteller-Zuordnung von MAC-Adressen (IEEE MA-L, erzeugt mit `tools/gen_oui.py`).

const TABLE: &[u8] = include_bytes!("oui.bin");

fn u32_at(pos: usize) -> usize {
    u32::from_be_bytes([TABLE[pos], TABLE[pos + 1], TABLE[pos + 2], TABLE[pos + 3]]) as usize
}

/// Herstellername (gekürzt) zum OUI der MAC-Adresse, falls in der IEEE-Liste registriert.
pub fn vendor(mac: [u8; 6]) -> Option<&'static str> {
    let entries = u32_at(0);
    let names = u32_at(4);
    let entry = |i: usize| &TABLE[8 + i * 5..8 + i * 5 + 5];
    let (mut lo, mut hi) = (0, entries);
    while lo < hi {
        let mid = (lo + hi) / 2;
        match entry(mid)[..3].cmp(&mac[..3]) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                let idx = u16::from_be_bytes([entry(mid)[3], entry(mid)[4]]) as usize;
                let ends = 8 + entries * 5;
                let block = ends + names * 4;
                let start = if idx == 0 {
                    0
                } else {
                    u32_at(ends + (idx - 1) * 4)
                };
                let end = u32_at(ends + idx * 4);
                return std::str::from_utf8(&TABLE[block + start..block + end]).ok();
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vendors_resolve() {
        assert!(
            vendor([0xb8, 0x3a, 0x08, 0xb8, 0xc9, 0xa0])
                .unwrap()
                .starts_with("Tenda")
        );
        assert!(
            vendor([0x3c, 0x37, 0x12, 0, 0x42, 0xd0])
                .unwrap()
                .starts_with("AVM")
        );
        assert_eq!(
            vendor([0x02, 0x7f, 0, 0, 0, 0]),
            None,
            "lokal administrierte MAC"
        );
    }

    #[test]
    fn table_is_sorted() {
        let n = u32_at(0);
        assert!(n > 30_000);
        for i in 1..n {
            assert!(TABLE[8 + (i - 1) * 5..8 + (i - 1) * 5 + 3] < TABLE[8 + i * 5..8 + i * 5 + 3]);
        }
    }
}
