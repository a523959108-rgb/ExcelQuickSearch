"""Installer smoke test. Only for Microsoft's disposable GitHub Actions runners."""

import ctypes as ct
from ctypes import wintypes as win
from hashlib import sha256
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import time
import urllib.request
import winreg

ROOT = Path(__file__).resolve().parents[1]
KEY = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ExcelQuickSearch"
PREVIOUS_VERSION = "0.3.1"
BASE_URL = f"https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/v{PREVIOUS_VERSION}"
PREVIOUS_SHA = "f1e5e8eb4461fefa4ad82bde44af2a98924232baa10ee5ca2e83ad47d57cbaa1"


def registered(name):
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY) as key:
        return winreg.QueryValueEx(key, name)[0].strip('"')


def simulate_version(version):
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY, 0, winreg.KEY_SET_VALUE) as key:
        winreg.SetValueEx(key, "DisplayVersion", 0, winreg.REG_SZ, version)


def install_previous(setup, folder):
    # /D must be unquoted and last, even with spaces in the destination.
    old = folder.parent / f"v{PREVIOUS_VERSION}-setup.exe"
    try:
        with urllib.request.urlopen(f"{BASE_URL}/ExcelQuickSearch-{PREVIOUS_VERSION}-x64-setup.exe", timeout=20) as response:
            old.write_bytes(response.read())
    except OSError as error:
        print(f"::warning::Cannot fetch the previous release ({error}). Simulating the old installation.")
        subprocess.run(f'"{setup}" /S /D={folder}', timeout=90, check=True)
        simulate_version(PREVIOUS_VERSION)
        (folder / "ExcelQuickSearch.exe").write_bytes(b"simulated previous binary")
    else:
        if sha256(old.read_bytes()).hexdigest() != PREVIOUS_SHA:
            raise RuntimeError("Old installer hash mismatch")
        subprocess.run(f'"{old}" /S /D={folder}', timeout=90, check=True)
        print(f"Installed the verified public release v{PREVIOUS_VERSION}")
    assert registered("DisplayVersion") == PREVIOUS_VERSION
    assert Path(registered("InstallLocation")) == folder


def click_update(process):
    # A button in a different process must be read with WM_GETTEXT.
    # BM_CLICK needs no foreground focus, mouse position, resolution or OCR.
    api = ct.WinDLL("user32", use_last_error=True)
    api.GetWindowThreadProcessId.argtypes = [win.HWND, ct.POINTER(win.DWORD)]
    api.GetDlgItem.argtypes = [win.HWND, ct.c_int]
    api.GetDlgItem.restype = win.HWND
    api.SendMessageTimeoutW.argtypes = [
        win.HWND, win.UINT, win.WPARAM, ct.c_void_p, win.UINT, win.UINT, ct.c_void_p
    ]
    api.PostMessageW.argtypes = [win.HWND, win.UINT, win.WPARAM, win.LPARAM]
    buttons = {}

    @ct.WINFUNCTYPE(win.BOOL, win.HWND, win.LPARAM)
    def inspect(hwnd, _):
        owner = win.DWORD()
        api.GetWindowThreadProcessId(hwnd, ct.byref(owner))
        if owner.value == process.pid:
            button = api.GetDlgItem(hwnd, 1)  # IDOK
            if button:
                label = ct.create_unicode_buffer(100)
                api.SendMessageTimeoutW(button, 0x000D, len(label), label, 2, 500, None)
                buttons[button] = label.value
        return True

    deadline = time.monotonic() + 30
    while process.poll() is None and time.monotonic() < deadline:
        buttons.clear()
        api.EnumWindows(inspect, 0)
        for handle, label in buttons.items():
            if label in ("更新", "Update"):
                if not api.PostMessageW(handle, 0x00F5, 0, 0):
                    raise ct.WinError(ct.get_last_error())
                print(f"Clicked {label!r} once")
                return
        time.sleep(0.1)
    raise RuntimeError(f"Update button not found, exit={process.poll()}, buttons={buttons}")


def main():
    if os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        raise RuntimeError("This test requires a disposable GitHub-hosted runner")
    try:
        winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY)
    except FileNotFoundError:
        pass
    else:
        raise RuntimeError("Refusing to update an existing installation on this machine")

    version = json.loads((ROOT / "tauri.conf.json").read_text(encoding="utf-8"))["version"]
    release = ROOT / "target/release"
    setup, = (release / "bundle/nsis").glob("*-setup.exe")
    fixture = Path(os.environ["RUNNER_TEMP"]) / "EQS upgrade"
    fixture.mkdir()
    folder = fixture / "应用 目录"
    install_previous(setup, folder)
    installed = folder / "ExcelQuickSearch.exe"
    # Tauri stamps NSIS payloads, then restores the unstamped portable EXE.
    binary = (release / installed.name).read_bytes()
    expected = sha256(binary.replace(b"__TAURI_BUNDLE_TYPE_VAR_UNK", b"__TAURI_BUNDLE_TYPE_VAR_NSS", 1)).digest()
    assert sha256(installed.read_bytes()).digest() != expected

    custom = fixture / "业务库.db"
    default = Path(os.environ["LOCALAPPDATA"]) / "ExcelQuickSearch/data/eqs_index.db"
    config = Path(os.environ["APPDATA"]) / "ExcelQuickSearch/bootstrap.json"
    config.parent.mkdir(parents=True, exist_ok=True)
    config.write_text(json.dumps({"db_path": str(custom), "settings": {"tray": True}}), encoding="utf-8")
    for db in (custom, default):
        db.parent.mkdir(parents=True, exist_ok=True)
        connection = sqlite3.connect(db)
        with connection:
            connection.execute("CREATE TABLE pinned_items AS SELECT 'HT-001' AS contract")
        connection.close()
    originals = {path: path.read_bytes() for path in (custom, default, config)}

    # No switches: exercise the exact UI a user sees by opening the installer.
    process = subprocess.Popen([setup])
    try:
        click_update(process)
        assert process.wait(timeout=90) == 0
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
    assert registered("DisplayVersion") == version
    assert Path(registered("InstallLocation")) == folder
    assert sha256(installed.read_bytes()).digest() == expected
    subprocess.run([installed, "--self-test"], check=True, timeout=30)
    print(f"Upgraded to {version} in {folder}")

    simulate_version("999.0.0")
    downgrade = subprocess.run([setup, "/S", "/UPDATE"], timeout=30)
    assert downgrade.returncode != 0 and registered("DisplayVersion") == "999.0.0"
    assert sha256(installed.read_bytes()).digest() == expected
    for path, data in originals.items():
        assert path.read_bytes() == data, f"Upgrade modified {path}"
    print("Downgrade blocked. Both databases and settings preserved byte for byte.")


if __name__ == "__main__":
    main()
