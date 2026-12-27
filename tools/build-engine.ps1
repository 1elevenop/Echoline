# HOST script. Checks, tests and builds the Rust audio engine (engine\). No admin needed.
# Puts echoline-engine.exe in out\tools, next to the app, which then shows the Mixer page.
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
    if (Test-Path 'target\release\echoline-engine.exe') {
        New-Item -ItemType Directory -Force '..\out\tools' | Out-Null
        Copy-Item 'target\release\echoline-engine.exe' '..\out\tools\' -Force
    }
}
finally { Pop-Location }
