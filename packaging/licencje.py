"""Zbiera licencje bibliotek wbudowanych w program. Użycie: python packaging/licencje.py PLIK"""

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def cargo(*args: str) -> str:
    return subprocess.run(
        ["cargo", *args], cwd=ROOT, check=True, capture_output=True, encoding="utf-8"
    ).stdout


def main(out: Path) -> None:
    tree = cargo("tree", "--locked", "-e", "normal", "--prefix", "none",
                 "-f", "{p}", "-p", "modnet", "-p", "modnet-gui")
    used = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    packages = json.loads(cargo("metadata", "--format-version", "1", "--locked"))["packages"]
    parts = ["NotVanilla zawiera poniższe biblioteki i fonty.\n"]
    missing = []
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        if (package["name"], "v" + package["version"]) not in used or package["source"] is None:
            continue
        folder = Path(package["manifest_path"]).parent
        texts = sorted(
            path for path in folder.iterdir()
            if path.is_file() and path.stem.upper().startswith(("LICEN", "COPYING", "NOTICE", "UNLICENSE"))
        )
        license_name = package["license"] or "patrz niżej"
        if not package["license"] and not texts:
            missing.append(package["name"])
        source = package["repository"] or "https://crates.io/crates/" + package["name"]
        parts.append(f"{'=' * 72}\n{package['name']} {package['version']} ({license_name})\n{source}\n")
        parts += [path.read_text(encoding="utf-8", errors="replace") for path in texts]
    if missing:
        sys.exit("Brak licencji: " + ", ".join(missing))
    for font in sorted((ROOT / "crates/gui/assets/fonts").glob("*-LICENSE.txt")):
        parts.append(f"{'=' * 72}\nFont {font.name.removesuffix('-LICENSE.txt')}\n")
        parts.append(font.read_text(encoding="utf-8"))
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(parts), encoding="utf-8")
    print(f"{out}: {len(used)} bibliotek")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
