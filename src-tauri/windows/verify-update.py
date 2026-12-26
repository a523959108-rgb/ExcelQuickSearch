"""Installer smoke test. Only for Microsoft's disposable GitHub Actions runners."""

import ctypes as ct
from ctypes import wintypes as win
from hashlib import sha256
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryFile
import time
import winreg

ROOT = Path(__file__).resolve().parents[1]
KEY = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ExcelQuickSearch Beta"
PREVIOUS_VERSION = "0.6.0-beta.2"
PREVIOUS_SHA256 = "4665ac6acdffaaca4809a41b446d3a43b7e439c27a173ca9c0d5390910ff78bb"


def registered(name):
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY) as key:
        return winreg.QueryValueEx(key, name)[0].strip('"')


def simulate_version(version):
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY, 0, winreg.KEY_SET_VALUE) as key:
        winreg.SetValueEx(key, "DisplayVersion", 0, winreg.REG_SZ, version)


def split_request(worker, op, db, **args):
    # Only the frozen worker has DuckDB installed. Keep stdin open until exit:
    # the worker treats an early EOF as a request to cancel the transaction.
    request = {"op": op, "args": {"db": str(db), **args}}
    with TemporaryFile() as output, subprocess.Popen(
        [worker], stdin=subprocess.PIPE, stdout=output
    ) as process:
        try:
            process.stdin.write(json.dumps(request).encode("utf-8") + b"\n")
            process.stdin.flush()
            assert process.wait(timeout=45) == 0, f"Splitter {op} failed"
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
        output.seek(0)
        reply = json.loads(output.readlines()[-1])
        assert "result" in reply, f"Splitter {op}: {reply}"
        return reply["result"]


def check_preserved(originals, stage):
    for path, data in originals.items():
        assert path.read_bytes() == data, f"{stage} modified {path}"
    print(f"{stage}: both SQLite indexes, standalone and Beta DuckDBs, and settings preserved byte for byte")


def install_previous(folder):
    setup = folder.parent / "previous.exe"
    url = (
        "https://github.com/a523959108-rgb/ExcelQuickSearch/releases/download/"
        f"v{PREVIOUS_VERSION}/ExcelQuickSearch-{PREVIOUS_VERSION}-x64-setup.exe"
    )
    subprocess.run(["curl.exe", "--fail", "--silent", "--show-error", "--location",
                    "--retry", "3", "--proto", "=https", "--output", setup, url],
                   check=True, timeout=180)
    if sha256(setup.read_bytes()).hexdigest() != PREVIOUS_SHA256:
        raise RuntimeError("Unexpected previous installer digest")
    # /D must be unquoted and last, even with spaces in the destination.
    subprocess.run(f'"{setup}" /S /D={folder}', timeout=90, check=True)
    print("Installed published Beta version", PREVIOUS_VERSION)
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

    tauri = json.loads((ROOT / "tauri.conf.json").read_text(encoding="utf-8"))
    version = tauri["version"]
    release = ROOT / "target/release"
    setup, = (release / "bundle/nsis").glob("*-setup.exe")
    fixture = Path(os.environ["RUNNER_TEMP"]) / "EQS upgrade"
    fixture.mkdir()
    folder = fixture / "应用 目录"
    install_previous(folder)
    installed = folder / "ExcelQuickSearchBeta.exe"
    # Tauri stamps NSIS payloads, then restores the unstamped portable EXE.
    binary = (release / installed.name).read_bytes()
    expected = sha256(binary.replace(b"__TAURI_BUNDLE_TYPE_VAR_UNK", b"__TAURI_BUNDLE_TYPE_VAR_NSS", 1)).digest()
    previous_binary = installed.read_bytes()
    assert sha256(previous_binary).digest() != expected

    custom = fixture / "业务库.db"
    local = Path(os.environ["LOCALAPPDATA"])
    default = local / "ExcelQuickSearch Beta/data/eqs_index.db"
    config = Path(os.environ["APPDATA"]) / "ExcelQuickSearch Beta/bootstrap.json"
    config.parent.mkdir(parents=True, exist_ok=True)
    config.write_text(json.dumps({"db_path": str(custom), "settings": {"tray": True}}), encoding="utf-8")
    for db in (custom, default):
        db.parent.mkdir(parents=True, exist_ok=True)
        connection = sqlite3.connect(db)
        with connection:
            connection.execute("CREATE TABLE pinned_items AS SELECT 'HT-001' AS contract")
        connection.close()
    stable = Path(os.environ["APPDATA"]) / "ExcelQuickSearch/bootstrap.json"
    stable.parent.mkdir(parents=True, exist_ok=True)
    with stable.open("xb") as f:
        f.write(b"stable config must remain untouched")
    # Seed different contents at the two real default locations. The former
    # standalone splitter's existing library must not replace the Beta library.
    standalone = local / "ExcelCustomerSplitter/splitter.duckdb"
    integrated = local / tauri["identifier"] / "splitter/splitter.duckdb"
    staged_worker = ROOT / "splitter-runtime/eqs-split.exe"
    sample = ROOT.parent / "splitter/test_samples/客户拆分测试数据_1.xlsx"
    split_request(staged_worker, "create", standalone)
    seeded = split_request(staged_worker, "import", standalone, files=[str(sample)])
    assert seeded["rows"] == 32
    split_request(staged_worker, "create", integrated)
    originals = {path: path.read_bytes() for path in (custom, default, config, stable, standalone, integrated)}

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
    check_preserved(originals, "Interactive upgrade")
    runtime = ROOT / "npu-runtime"
    for item in runtime.rglob("*"):
        if item.is_file():
            payload = folder / "npu" / item.relative_to(runtime)
            assert payload.read_bytes() == item.read_bytes(), f"Missing or incorrect NPU payload: {payload}"
    print("All installed NPU runtime and license files match the staging directory")
    runtime = ROOT / "splitter-runtime"
    for item in runtime.rglob("*"):
        if item.is_file():
            payload = folder / "splitter" / item.relative_to(runtime)
            assert payload.read_bytes() == item.read_bytes(), f"Missing or incorrect splitter payload: {payload}"
    subprocess.run([folder / "splitter/eqs-split.exe", "--self-test"], check=True, timeout=60)
    print("Installed splitter runtime matches staged files and passes self-test")
    subprocess.run([installed, "--self-test"], check=True, timeout=30)
    print(f"Upgraded to {version} in {folder}")

    # Exercise the updater's passive path too. Restore the old binary so a
    # registry-only change cannot pass. Tauri NSIS forwards /ARGS to the /R
    # relaunch, running the isolated self-test instead of opening the WebView.
    simulate_version(PREVIOUS_VERSION)
    installed.write_bytes(previous_binary)
    subprocess.run([setup, "/P", "/UPDATE", "/R", "/ARGS", "--self-test"], check=True, timeout=90)
    assert registered("DisplayVersion") == version
    assert Path(registered("InstallLocation")) == folder
    assert sha256(installed.read_bytes()).digest() == expected
    check_preserved(originals, "Passive upgrade /P /UPDATE /R /ARGS --self-test")
    subprocess.run([installed, "--self-test"], check=True, timeout=30)
    worker = folder / "splitter/eqs-split.exe"
    for db, count in ((standalone, 32), (integrated, 0)):
        page = split_request(worker, "lookup", db, q="", field="", offset=0, limit=1)
        assert page["total"] == count, f"Unexpected split records after update in {db}"
    print("Installed worker reopened standalone (32 rows) and Beta (0 rows) DuckDBs independently")

    assert split_request(worker, "query_source", standalone) == {"rows": 32}
    check_preserved(originals, "Read-only query snapshot")

    simulate_version("999.0.0")
    downgrade = subprocess.run([setup, "/S", "/UPDATE"], timeout=30)
    assert downgrade.returncode != 0 and registered("DisplayVersion") == "999.0.0"
    assert sha256(installed.read_bytes()).digest() == expected
    check_preserved(originals, "Downgrade blocked")


if __name__ == "__main__":
    main()
