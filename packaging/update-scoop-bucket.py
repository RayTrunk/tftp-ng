"""Setzt Version, URL und SHA256 in bucket/tftp-ng.json auf ein neues Release.

Aufruf (im Release-Job der CI, aus dem Wurzelverzeichnis des Repos):
    python3 packaging/update-scoop-bucket.py 0.7.2 dist/tftp-ng-windows-x64.zip

Gibt "unchanged" aus, wenn das Manifest schon auf diesem Stand ist.
"""

import hashlib
import json
import sys
from pathlib import Path

MANIFEST = Path("bucket/tftp-ng.json")
URL = "https://github.com/RayTrunk/tftp-ng/releases/download/v{version}/tftp-ng-windows-x64.zip"


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    version = sys.argv[1].removeprefix("v")
    digest = hashlib.sha256(Path(sys.argv[2]).read_bytes()).hexdigest()

    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    arch = manifest["architecture"]["64bit"]
    new = (version, URL.format(version=version), digest)
    if (manifest["version"], arch["url"], arch["hash"]) == new:
        print("unchanged")
        return 0
    manifest["version"], arch["url"], arch["hash"] = new
    MANIFEST.write_text(json.dumps(manifest, indent=4, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
    print(f"bucket/tftp-ng.json -> {version} ({digest})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
