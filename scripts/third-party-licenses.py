"""Collects the licences of the libraries built into Zipline.

Run from the repository root: python scripts/third-party-licenses.py
"""

import json
import subprocess
from pathlib import Path

OUT = Path("target/THIRD-PARTY-LICENSES.txt")
NAMES = ("license", "licence", "copying", "notice", "copyright", "unlicense")

metadata = json.loads(
    subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked"]
        + ["--filter-platform", "x86_64-pc-windows-msvc"]
        + ["--filter-platform", "i686-pc-windows-msvc"]
    )
)
used = {node["id"] for node in metadata["resolve"]["nodes"]}
packages, texts = [], {}
for p in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
    if p["id"] not in used or p["source"] is None:
        continue
    name = f"{p['name']} {p['version']}"
    packages.append(f"{name}: {p['license'] or 'see its files'} {p['repository'] or ''}".rstrip())
    for f in sorted(Path(p["manifest_path"]).parent.iterdir()):
        if f.is_file() and f.name.lower().startswith(NAMES):
            text = f.read_text(encoding="utf8", errors="replace").strip()
            texts.setdefault(text, []).append(name)

font = Path("crates/zipline/assets/fonts/OFL.txt").read_text(encoding="utf8").strip()
texts[font] = ["Geist font"]
line = "\n" + "=" * 78 + "\n"
OUT.parent.mkdir(exist_ok=True)
OUT.write_text(
    "Zipline is built with these libraries, the Rust standard library\n"
    "(MIT OR Apache-2.0, https://github.com/rust-lang/rust), Lucide icons\n"
    "(ISC, https://lucide.dev) and the Geist font. Their licences follow.\n\n"
    + "\n".join(packages)
    + "".join(f"{line}{', '.join(names)}{line}\n{text}\n" for text, names in texts.items()),
    encoding="utf8",
)
print(f"{len(packages)} libraries, {len(texts)} licence texts")
