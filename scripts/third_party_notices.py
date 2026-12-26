"""Writes THIRD-PARTY-NOTICES.txt from the libraries linked into 5cMonitor on Windows and macOS.

Run from the project folder after changing dependencies: python scripts/third_party_notices.py
"""

import json
import pathlib
import subprocess


def cargo(*args):
    return subprocess.run(["cargo", *args], check=True, capture_output=True, encoding="utf-8").stdout


linked = set()
for target in ("x86_64-pc-windows-msvc", "aarch64-apple-darwin"):
    options = ("--target", target, "-e", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}")
    tree = cargo("tree", "--locked", *options)
    linked |= {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
packages = json.loads(cargo("metadata", "--locked", "--format-version", "1"))["packages"]

by_licence = {}
for p in packages:
    if (p["name"], "v" + p["version"]) not in linked or p["name"] == "five-c-monitor":
        continue
    folder = pathlib.Path(p["manifest_path"]).parent
    # The MIT licence where there is a choice, or else the library's only one.
    names = ("license-mit", "license-mit.txt", "license", "license.txt")
    files = [f for name in names for f in folder.iterdir() if f.name.lower() == name]
    if not files and p["repository"] == "https://github.com/madsmtm/objc2":
        # Its packages leave the licence out. This is LICENSE-MIT.txt from the repository.
        files = [pathlib.Path(__file__).with_name("objc2-license.txt")]
    if not files:
        raise SystemExit(f"No licence file found for {p['name']}")
    text = files[0].read_text(encoding="utf-8").replace("\r\n", "\n").strip()
    by_licence.setdefault(text, []).append(f"{p['name']} {p['version']}")

parts = ["5cMonitor includes these open-source libraries, each used under the licence below its name."]
for text, names in sorted(by_licence.items(), key=lambda item: item[1]):
    parts.append("=" * 78 + "\n" + "\n".join(sorted(names)) + "\n" + "-" * 78 + "\n" + text)
pathlib.Path("THIRD-PARTY-NOTICES.txt").write_text("\n\n".join(parts) + "\n", encoding="utf-8", newline="\n")
