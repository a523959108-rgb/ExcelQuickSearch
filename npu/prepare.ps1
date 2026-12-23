# Build-time only, from the repository root: pwsh -File npu/prepare.ps1
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$work = Join-Path ([IO.Path]::GetTempPath()) ("eqs-npu-" + [Guid]::NewGuid())
$out = Join-Path $PSScriptRoot '../src-tauri/npu-runtime'
New-Item -ItemType Directory -Path $work | Out-Null
try {
    python "$PSScriptRoot/extract.py" "$work"
    if ($LASTEXITCODE) { throw 'OpenVINO extraction failed' }
    cmake -S "$PSScriptRoot" -B "$work/build" -G 'Visual Studio 17 2022' -A x64 "-DOV_ROOT=$work/openvino"
    if ($LASTEXITCODE) { throw 'NPU helper configuration failed' }
    cmake --build "$work/build" --config Release
    if ($LASTEXITCODE) { throw 'NPU helper build failed' }
    Copy-Item "$work/build/Release/eqs-npu.exe" "$work/stage/"
    Copy-Item "$work/stage" "$work/test" -Recurse
    Copy-Item "$work/openvino_intel_cpu_plugin.dll" "$work/test/"
    & "$work/test/eqs-npu.exe" --self-test-cpu
    if ($LASTEXITCODE) { throw 'OpenVINO C API CPU numerical verification failed' }
    New-Item -ItemType Directory -Path $out -Force | Out-Null
    Copy-Item "$work/stage/*" $out -Recurse -Force
    if (Test-Path "$out/openvino_intel_cpu_plugin.dll") { throw 'Unexpected CPU plugin in output' }
    Get-ChildItem -File -Recurse $out | Measure-Object -Property Length -Sum
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
