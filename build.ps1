# Builds the Virtual Audio Cable driver package.
# Usage: .\build.ps1 [-Configuration Debug|Release]
# Needs: VS 2022 Build Tools with MSVC v143, Spectre-mitigated libs and the
# "Windows Driver Kit" component, plus NuGet (winget install Microsoft.NuGet).
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Debug'
)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$nuget = (Get-Command nuget -ErrorAction SilentlyContinue).Source
if (-not $nuget) { $nuget = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Links\nuget.exe' }
& $nuget restore packages.config -PackagesDirectory packages -NonInteractive -Source https://api.nuget.org/v3/index.json
if ($LASTEXITCODE -ne 0) { throw "nuget restore failed ($LASTEXITCODE)" }

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -products * -latest -version '[17.0,18.0)' -property installationPath
# 64-bit MSBuild is required: the WDK post-build checks (InfVerif, ApiValidator)
# load host tools that match MSBuild's own architecture, and the x64 WDK package has only x64 tools.
$msbuild = Join-Path $vs 'MSBuild\Current\Bin\amd64\MSBuild.exe'

# Test-sign with our own "Echoline Test" certificate (created once in CurrentUser\My) instead of the
# WDK's auto-generated one, whose name contains the Windows user name of the build PC.
$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq 'CN=Echoline Test' -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) } |
    Sort-Object NotAfter -Descending | Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Echoline Test' -FriendlyName 'Echoline Test' `
        -CertStoreLocation Cert:\CurrentUser\My -KeyUsage DigitalSignature -HashAlgorithm SHA256 -KeyLength 2048 `
        -NotAfter (Get-Date).AddYears(10)
    Write-Host "Created test-signing certificate CN=Echoline Test ($($cert.Thumbprint))"
}

& $msbuild driver\SimpleAudioSample.sln /p:Configuration=$Configuration /p:Platform=x64 "/p:TestCertificate=Echoline Test|$($cert.Thumbprint)" /m /nr:false /nologo /v:minimal
if ($LASTEXITCODE -ne 0) { throw "build failed ($LASTEXITCODE)" }

Write-Host "Package: $PSScriptRoot\driver\x64\$Configuration\package"
