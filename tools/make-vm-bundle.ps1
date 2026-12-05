# HOST script. Builds the driver and gathers everything the test VM needs into one folder.
# Usage: .\tools\make-vm-bundle.ps1 [-Configuration Debug|Release] [-NoBuild]
# Output: out\vm-bundle-<Configuration>\  (copy this whole folder to the VM)
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Debug',
    [switch]$NoBuild
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

if (-not $NoBuild) { & "$root\build.ps1" -Configuration $Configuration }

$pkg    = "$root\driver\x64\$Configuration\package"
$cer    = "$root\driver\x64\$Configuration\package.cer"
$devcon = Get-ChildItem "$root\packages\Microsoft.Windows.WDK.x64.*\c\tools\*\x64\devcon.exe" | Select-Object -First 1
foreach ($p in @($pkg, $cer)) { if (-not (Test-Path $p)) { throw "Missing $p - build first." } }
if (-not $devcon) { throw "devcon.exe not found under packages\ - run build.ps1 first." }

$out = "$root\out\vm-bundle-$Configuration"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force "$out\package" | Out-Null

Copy-Item "$pkg\*" "$out\package\"
Copy-Item $cer "$out\VirtualCableTest.cer"
Copy-Item $devcon.FullName "$out\devcon.exe"
Copy-Item "$PSScriptRoot\vm\*.ps1" $out
Copy-Item "$root\docs\VM-TEST-M1.md" $out
if (Test-Path "$root\out\tools\echoline_test.exe") { Copy-Item "$root\out\tools\echoline_test.exe" $out }   # loopback tester (tools\build-tester.ps1)

$commit = (git -C $root rev-parse --short HEAD) 2>$null
"Configuration: $Configuration`r`nCommit: $commit`r`nBuilt: $(Get-Date -Format s)" | Set-Content "$out\BUILD-INFO.txt"

Write-Host "VM bundle ready: $out"
Get-ChildItem -Recurse $out | Select-Object -ExpandProperty FullName
