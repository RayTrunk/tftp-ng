"""Erzeugt src/oui.bin aus der IEEE-MA-L-Liste (https://standards-oui.ieee.org/oui/oui.csv).

Aufruf: python tools/gen_oui.py oui.csv src/oui.bin

Format (alle Zahlen big-endian):
  u32 Anzahl Einträge N, u32 Anzahl Namen M
  N × (3 Byte OUI, u16 Namensindex), nach OUI sortiert
  M × u32 Endoffset im Namensblock
  Namensblock (UTF-8, ohne Trenner)
"""
import csv
import re
import struct
import sys

SUFFIX = re.compile(
    r"[\s,.]*\b(co|corp|corporation|inc|incorporated|ltd|limited|llc|gmbh|ag|s\.?a|b\.?v|"
    r"pty|plc|kg|oy|ab|as|srl|spa|company|technology|technologies|electronics)\b\.?\s*$",
    re.I,
)


def short(name: str) -> str:
    name = " ".join(name.split())
    for _ in range(4):  # "Foo Technology Co., Ltd." → "Foo"
        cut = SUFFIX.sub("", name).strip(" ,.")
        if not cut or cut == name:
            break
        name = cut
    return name[:48]


src, dst = sys.argv[1], sys.argv[2]
entries = {}
with open(src, encoding="utf-8", newline="") as f:
    for row in csv.DictReader(f):
        if row["Registry"] == "MA-L" and len(row["Assignment"]) == 6:
            entries[bytes.fromhex(row["Assignment"])] = short(row["Organization Name"])

names = sorted(set(entries.values()))
index = {n: i for i, n in enumerate(names)}
out = bytearray(struct.pack(">II", len(entries), len(names)))
for oui in sorted(entries):
    out += oui + struct.pack(">H", index[entries[oui]])
block, ends = bytearray(), []
for n in names:
    block += n.encode("utf-8")
    ends.append(len(block))
assert len(block) < 1 << 32 and len(names) < 1 << 16
out += b"".join(struct.pack(">I", e) for e in ends) + block
open(dst, "wb").write(out)
print(f"{len(entries)} OUIs, {len(names)} Namen, {len(out)} Byte")
