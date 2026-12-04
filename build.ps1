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

& $msbuild driver\SimpleAudioSample.sln /p:Configuration=$Configuration /p:Platform=x64 /m /nr:false /nologo /v:minimal
if ($LASTEXITCODE -ne 0) { throw "build failed ($LASTEXITCODE)" }

Write-Host "Package: $PSScriptRoot\driver\x64\$Configuration\package"
