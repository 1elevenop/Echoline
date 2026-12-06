# HOST script. Builds the Release driver and the manager and puts the test-signed Echoline
# installer in out\Echoline-<version>\ plus a .zip of it. It installs nothing.
# Usage: .\tools\make-release.ps1 [-NoBuild]
param([switch]$NoBuild, [string]$OutDir)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$version = '1.0.0'

if (-not $NoBuild) {
    & "$root\build.ps1" -Configuration Release
    & "$PSScriptRoot\build-manager.ps1"
}

$pkg = "$root\driver\x64\Release\package"
$cer = "$root\driver\x64\Release\package.cer"
$need = @("$pkg\echoline.sys", "$pkg\echoline.inf", "$pkg\echoline.cat", $cer, "$root\out\tools\echoline.exe", "$root\out\tools\EcholineManager.exe")
foreach ($p in $need) { if (-not (Test-Path $p)) { throw "Missing $p - build first." } }
$infVer = (Select-String "$pkg\echoline.inf" -Pattern '^DriverVer').Line
if ($infVer -notmatch [regex]::Escape("$version.0")) { throw "INF version is '$infVer', expected $version.0" }

$out = if ($OutDir) { $OutDir } else { "$root\out\Echoline-$version" }
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force "$out\driver" | Out-Null
Copy-Item "$pkg\echoline.sys", "$pkg\echoline.inf", "$pkg\echoline.cat" "$out\driver\"
Copy-Item $cer "$out\echoline-test.cer"
Copy-Item "$root\out\tools\echoline.exe", "$root\out\tools\EcholineManager.exe" $out
Copy-Item "$PSScriptRoot\installer\*" $out
Copy-Item "$root\LICENSE" "$out\LICENSE.txt"; Copy-Item "$root\NOTICE.md" "$out\NOTICE.txt"
$commit = (git -C $root rev-parse --short HEAD) 2>$null
"$version`r`nCommit: $commit`r`nBuilt: $(Get-Date -Format s)" | Set-Content "$out\VERSION.txt"

$zip = "$out.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path "$out\*" -DestinationPath $zip
Write-Host "Release ready: $out  ($zip)"
Get-ChildItem $out -Recurse -File | ForEach-Object { "  {0,-28} {1,10:N0}" -f $_.FullName.Substring($out.Length + 1), $_.Length }
