# Build from the repository root with Python 3.13 x64.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$env:PYTHONUTF8 = '1'
$stage = Join-Path $PSScriptRoot '../src-tauri/splitter-runtime'
$work = Join-Path ([IO.Path]::GetTempPath()) ("eqs-split-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
Push-Location -LiteralPath $PSScriptRoot
try {
    # Build in a clean environment to avoid optional scientific packages on the runner.
    python -m venv "$work/env"
    if ($LASTEXITCODE) { throw 'Could not create splitter build environment' }
    $py = "$work/env/Scripts/python.exe"
    & $py -m pip install -r requirements.txt
    if ($LASTEXITCODE) { throw 'Splitter dependency installation failed' }
    & $py -m unittest -v
    if ($LASTEXITCODE) { throw 'Splitter tests failed' }
    & $py "$PSScriptRoot/verify_budget.py"
    if ($LASTEXITCODE) { throw 'Legacy DuckDB compact-copy import regression failed' }
    & $py -m PyInstaller --noconfirm --clean --onedir --console --hidden-import _duckdb --copy-metadata duckdb --copy-metadata openpyxl --copy-metadata et-xmlfile --distpath "$work/dist" --workpath "$work/build" --specpath "$work" --name eqs-split "$PSScriptRoot/worker.py"
    if ($LASTEXITCODE) { throw 'Splitter packaging failed' }
    $package = Join-Path $work 'dist/eqs-split'
    Copy-Item customer_config.json,regions.json $package
    $pythonHome = & $py -c "import sys; print(sys.base_prefix)"
    Copy-Item (Join-Path $pythonHome 'LICENSE.txt') "$package/PYTHON-LICENSE.txt"
    & "$package/eqs-split.exe" --self-test
    if ($LASTEXITCODE) { throw 'Bundled splitter self-test failed' }
    & $py "$PSScriptRoot/verify_wide.py" "$package/eqs-split.exe"
    if ($LASTEXITCODE) { throw 'Bundled splitter wide XLSX regression failed' }
    if (Test-Path $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    Copy-Item $package $stage -Recurse
} finally {
    Pop-Location
    Remove-Item -LiteralPath $work -Recurse -Force
}
