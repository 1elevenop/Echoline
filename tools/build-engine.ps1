# HOST script. Checks, tests and builds the Rust audio engine (engine\). No admin needed.
# Builds the engine and x64 virtual ASIO DLL for packaging and runs the standalone test host.
# Needs Rust (winget install Rustlang.Rustup); rustup installs the version in engine\rust-toolchain.toml.
param([switch]$NoTest)
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path (Split-Path $PSScriptRoot -Parent) 'engine')
try {
    function RunCargo([string[]]$a) { & cargo @a; if ($LASTEXITCODE -ne 0) { throw "cargo $($a -join ' ') failed ($LASTEXITCODE)" } }
    if (-not $NoTest) {
        RunCargo 'fmt', '--all', '--check'
        RunCargo 'clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings'
        RunCargo 'test', '--workspace', '--release', '--locked'
    }
    RunCargo 'build', '--workspace', '--release', '--locked'
    if ($IsWindows -or $env:OS -eq 'Windows_NT') {
        New-Item -ItemType Directory -Force '..\out\tools' | Out-Null
        Copy-Item 'target\release\echoline-engine.exe' '..\out\tools\' -Force
        Copy-Item 'target\release\echoline_asio_driver.dll' '..\out\tools\echoline-asio.dll' -Force
        if (-not $NoTest) {
            & .\target\release\asio-test-host.exe
            if ($LASTEXITCODE -ne 0) { throw 'Virtual ASIO test host failed' }
        }
    }
}
finally { Pop-Location }
