# HOST script. Checks, tests and builds the Rust audio engine (engine\). No admin needed.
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
}
finally { Pop-Location }
