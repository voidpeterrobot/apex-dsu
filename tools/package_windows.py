"""Package the portable Windows build and its matching Rust source."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parent.parent
DOCUMENTS = ("LICENSE", "README.md", "CREDITS.md", "VALIDATION.md", "docs/panel.png")


def verify_and_hash(archive):
    with ZipFile(archive) as z:
        if z.testzip() is not None:
            raise ValueError("ZIP integrity check failed")
    checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
    archive.with_suffix(".zip.sha256").write_text(
        f"{checksum}  {archive.name}\n", encoding="ascii", newline="\n"
    )
    print(archive, checksum)


def package_source(dest, version, packages):
    # Allowlist build inputs. A developer checkout can have private notes,
    # controller captures and a local copy of the hardware reference.
    folder = f"apex-dsu-{version}-source"
    archive = dest / (folder + ".zip")
    files = ["Cargo.toml", "Cargo.lock", "tools/check_dsu.py", "tools/package_windows.py"]
    with ZipFile(archive, "w", ZIP_DEFLATED, compresslevel=9) as z:
        for entry in [*DOCUMENTS, *files]:
            z.write(ROOT / entry, f"{folder}/{entry}")
        for package in packages:
            if package["source"] is not None:
                continue
            manifest = Path(package["manifest_path"])
            crate = manifest.parent
            z.write(manifest, f"{folder}/{manifest.relative_to(ROOT).as_posix()}")
            for subdir in ("src", "tests"):
                for path in sorted((crate / subdir).rglob("*.rs")):
                    z.write(path, f"{folder}/{path.relative_to(ROOT).as_posix()}")
    verify_and_hash(archive)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/release")
    args = parser.parse_args()
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"],
        cwd=ROOT,
    ))
    packages = metadata["packages"]
    version = next(p["version"] for p in packages if p["name"] == "apex-dsud")
    folder = f"apex-dsu-{version}-windows-x64"
    dest = ROOT / "dist"
    dest.mkdir(exist_ok=True)
    archive = dest / (folder + ".zip")
    with ZipFile(archive, "w", ZIP_DEFLATED, compresslevel=9) as z:
        for name in ["apex-dsud.exe", "apex-dsuctl.exe", "apex-dsu.exe"]:
            binary = args.bin / name
            # Check for x86-64 PE, catching stale or wrong-target artifacts.
            data = binary.read_bytes()
            pe = int.from_bytes(data[60:64], "little")
            if data[:2] != b"MZ" or data[pe:pe+6] != b"PE\0\0\x64\x86":
                raise ValueError(f"Expected an x64 executable: {binary}")
            z.write(binary, folder + "/" + name)
        for doc in DOCUMENTS:
            z.write(ROOT / doc, folder + "/" + doc)
        for package in packages:
            if package["source"] is None:
                continue
            crate = Path(package["manifest_path"]).parent
            notices = [f for f in crate.iterdir() if f.is_file()
                       and f.name.lower().startswith(("license", "notice"))]
            if not notices:
                raise ValueError(f"Missing license for {package['name']}")
            for notice in sorted(notices):
                z.write(notice, f"{folder}/licenses/{crate.name}/{notice.name}")
    verify_and_hash(archive)
    package_source(dest, version, packages)


if __name__ == "__main__":
    main()
