"""Sign the verified Windows Beta release locally. Requires OpenSSL 3 or newer."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
PUBLIC = ROOT / "src-tauri/windows/beta-update.pub"
DEFAULT_KEY = Path.home() / ".config/ExcelQuickSearch/beta-update-ed25519.pem"


def sign(payload, key):
    public = subprocess.check_output(["openssl", "pkey", "-in", key, "-pubout", "-outform", "DER"])
    if public != bytes.fromhex("302a300506032b6570032100" + PUBLIC.read_text().strip()):
        raise ValueError("Not the Beta release key pinned by this app")
    with tempfile.TemporaryDirectory() as folder:
        data = Path(folder) / "payload"
        data.write_bytes(payload.encode("utf-8"))
        sig = subprocess.check_output(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", data])
        if len(sig) != 64:
            raise ValueError("Unexpected signature size")
    return json.dumps(dict(payload=payload, signature=sig.hex()), ensure_ascii=False) + "\n"


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("folder", type=Path, help="Extracted and verified Windows Actions downloads")
    cli.add_argument("--notes", required=True)
    cli.add_argument("--key", type=Path, default=DEFAULT_KEY)
    args = cli.parse_args()
    version = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))["version"]
    if not re.fullmatch(r"\d+\.\d+\.\d+-beta\.\d+", version) or not 0 < len(args.notes.encode()) <= 4096:
        cli.error("Expected a Beta version and short notes")
    hashes = {name: digest.lower() for digest, name in
              (line.split() for line in (args.folder / "SHA256SUMS.txt").read_text().splitlines())}
    manifest = dict(channel="beta-windows-x64", version=version, notes=args.notes)
    for kind, suffix in [("setup", "setup.exe"), ("portable", "portable.zip")]:
        name = f"ExcelQuickSearch-{version}-x64-{suffix}"
        path = args.folder / name
        with path.open("rb") as f:
            digest = hashlib.file_digest(f, "sha256").hexdigest()
        if digest != hashes[name] or not 0 < path.stat().st_size <= 512 * 1024**2:
            raise ValueError(f"Artifact failed verification: {name}")
        manifest[kind] = dict(size=path.stat().st_size, sha256=digest)
    signed = sign(json.dumps(manifest, ensure_ascii=False, separators=(",", ":")), args.key)
    (args.folder / "windows-x64.json").write_bytes(signed.encode("utf-8"))


if __name__ == "__main__":
    main()
