# HOST script. Builds the Release driver, the manager and the mixer engine (needs Rust) and puts the test-signed Echoline
# installer in out\Echoline-<version>\ plus a .zip of it. It installs nothing.
# Usage: .\tools\make-release.ps1 [-NoBuild]
param([switch]$NoBuild, [string]$OutDir)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$version = '1.2.1'

if (-not $NoBuild) {
    & "$root\build.ps1" -Configuration Release
    & "$PSScriptRoot\build-engine.ps1"
    & "$PSScriptRoot\build-manager.ps1"
}

$pkg = "$root\driver\x64\Release\package"
$cer = "$root\driver\x64\Release\package.cer"
$need = @("$pkg\echoline.sys", "$pkg\echoline.inf", "$pkg\echoline.cat", $cer, "$root\out\tools\echoline.exe", "$root\out\tools\EcholineManager.exe", "$root\out\tools\echoline-engine.exe", "$root\out\tools\echoline-asio.dll")
foreach ($p in $need) { if (-not (Test-Path $p)) { throw "Missing $p - build first." } }
$infVer = (Select-String "$pkg\echoline.inf" -Pattern '^DriverVer').Line
if ($infVer -notmatch [regex]::Escape("$version.0")) { throw "INF version is '$infVer', expected $version.0" }

$out = if ($OutDir) { $OutDir } else { "$root\out\Echoline-$version" }
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force "$out\driver" | Out-Null
Copy-Item "$pkg\echoline.sys", "$pkg\echoline.inf", "$pkg\echoline.cat" "$out\driver\"
Copy-Item $cer "$out\echoline-test.cer"
Copy-Item "$root\out\tools\echoline.exe", "$root\out\tools\EcholineManager.exe", "$root\out\tools\echoline-engine.exe", "$root\out\tools\echoline-asio.dll" $out
Copy-Item "$PSScriptRoot\installer\*" $out
Copy-Item "$root\LICENSE" "$out\LICENSE.txt"; Copy-Item "$root\NOTICE.md" "$out\NOTICE.txt"
# Sign everything in the package that runs with admin rights, and the mixer engine, with the same "Echoline Test" certificate
# as the driver (build.ps1). The app's updater installs an update only when these signatures match the
# certificate that signed the running EcholineManager.exe, and echoline-test.cer is that certificate.
$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq 'CN=Echoline Test' -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) } |
    Sort-Object NotAfter -Descending | Select-Object -First 1
if (-not $cert) { throw "No 'CN=Echoline Test' signing certificate in CurrentUser\My - run .\build.ps1 first." }
$cerThumb = (New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 $cer).Thumbprint
$catThumb = (Get-AuthenticodeSignature "$out\driver\echoline.cat").SignerCertificate.Thumbprint
if ($cerThumb -ne $cert.Thumbprint -or $catThumb -ne $cert.Thumbprint) {
    throw "Certificate mismatch: signing $($cert.Thumbprint), package.cer $cerThumb, echoline.cat $catThumb. Rebuild the driver."
}
foreach ($f in 'Install.ps1', 'Uninstall.ps1', 'echoline.exe', 'EcholineManager.exe', 'echoline-engine.exe', 'echoline-asio.dll') {
    $sig = Set-AuthenticodeSignature -FilePath (Join-Path $out $f) -Certificate $cert -HashAlgorithm SHA256
    # On the build PC the self-signed root is not trusted, so the status is UnknownError; the signer is what matters.
    if ($sig.SignerCertificate.Thumbprint -ne $cert.Thumbprint) { throw "Signing $f failed: $($sig.StatusMessage)" }
}
Write-Host "Signed with $($cert.Thumbprint)"

$commit = (git -C $root rev-parse --short HEAD) 2>$null
"$version`r`nCommit: $commit`r`nBuilt: $(Get-Date -Format s)" | Set-Content "$out\VERSION.txt"

$zip = "$out.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path "$out\*" -DestinationPath $zip
# Checksum for the app's updater (it also uses GitHub's own asset digest when there is one).
$sha = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
"$sha  $(Split-Path $zip -Leaf)" | Set-Content "$zip.sha256" -Encoding ascii
Write-Host "Release ready: $out  ($zip)"
Write-Host "SHA-256: $sha"
Write-Host "Publish (tag and file names must match, the app looks for Echoline-<version>.zip):"
Write-Host "  gh release create v$version `"$zip`" `"$zip.sha256`" --title `"Echoline $version`""
Get-ChildItem $out -Recurse -File | ForEach-Object { "  {0,-28} {1,10:N0}" -f $_.FullName.Substring($out.Length + 1), $_.Length }
