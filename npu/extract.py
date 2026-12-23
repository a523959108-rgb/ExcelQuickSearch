"""Verify and extract only the x64 C API, plugin runtime and notices."""
import hashlib
import io
import sys
import urllib.request
import zipfile
from pathlib import Path

URL = "https://files.pythonhosted.org/packages/64/c2/582bd6d01fc6588bfe35c0f363d294a54daa4587cafe30e932fa51420d04/openvino-2025.4.1-20426-cp312-cp312-win_amd64.whl"
SHA256 = "c50293d1463698012eaa526dcc83f841b85a3f4952eea4c9445c83e0346f8e80"
LICENSES = "openvino-2025.4.1.dist-info/licenses/"
PLUGINS = (
    "openvino_c.dll", "openvino.dll", "openvino_ir_frontend.dll",
    "openvino_intel_npu_plugin.dll", "tbb12.dll", "tbbbind_2_5.dll",
    "tbbmalloc.dll", "tbbmalloc_proxy.dll",
)


def extract(root: Path, wheel: bytes):
    if hashlib.sha256(wheel).hexdigest() != SHA256:
        raise ValueError("OpenVINO SHA256 mismatch")
    stage = root / "stage"
    stage.mkdir()
    with zipfile.ZipFile(io.BytesIO(wheel)) as archive:
        for name in archive.namelist():
            if name.startswith("openvino/include/") or name == "openvino/libs/openvino_c.lib":
                archive.extract(name, root)
            if name.startswith(LICENSES) and not name.endswith("/"):
                notice = stage / "licenses" / name[len(LICENSES):]
                notice.parent.mkdir(exist_ok=True, parents=True)
                notice.write_bytes(archive.read(name))
        for dll in PLUGINS:
            (stage / dll).write_bytes(archive.read("openvino/libs/" + dll))
        # This plugin stays in the temporary self-test directory.
        cpu = "openvino_intel_cpu_plugin.dll"
        (root / cpu).write_bytes(archive.read("openvino/libs/" + cpu))
    if not (stage / "licenses/LICENSE").exists() or len(list((stage / "licenses").rglob("*.txt"))) < 3:
        raise ValueError("Missing source package notices")
    (stage / "ORIGIN.txt").write_text(
        "Unmodified OpenVINO 2025.4.1 x64 binaries. See licenses/ for the license and notices.\n"
        f"{URL}\nSHA256 {SHA256}\n"
        "Optional. Requires Intel NPU driver and Microsoft Visual C++ 2015-2022 x64 Runtime.\n"
        "Run eqs-npu.exe --self-test to verify NPU execution. Exit 0 means verified.\n",
        encoding="ascii",
    )


if __name__ == "__main__":
    if len(sys.argv) > 2:
        data = Path(sys.argv[2]).read_bytes()
    else:
        with urllib.request.urlopen(URL, timeout=90) as source:
            data = source.read(64 * 1024 * 1024)
    extract(Path(sys.argv[1]), data)
