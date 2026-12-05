# HOST script. Builds and tests the manager (manager\VCable.sln), then publishes vcable.exe
# as one self-contained file (runs on the VM without a .NET runtime) to out\tools\vcable.exe.
# Needs the .NET 8 SDK (winget install Microsoft.DotNet.SDK.8). No admin needed.
param([switch]$NoTest)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
# A shell opened before the SDK was installed may not have dotnet on PATH yet.
if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) {
    $env:PATH = [Environment]::GetEnvironmentVariable('PATH', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('PATH', 'User')
}
$sln = Join-Path $root 'manager\VCable.sln'
if (-not $NoTest) {
    dotnet test $sln --nologo -v quiet
    if ($LASTEXITCODE -ne 0) { throw "manager tests failed ($LASTEXITCODE)" }
}
$out = Join-Path $root 'out\tools'
dotnet publish (Join-Path $root 'manager\vcable\vcable.csproj') -c Release -o $out --nologo -v quiet
if ($LASTEXITCODE -ne 0) { throw "publishing vcable.exe failed ($LASTEXITCODE)" }
dotnet publish (Join-Path $root 'manager\VCable.Gui\VCable.Gui.csproj') -c Release -o $out --nologo -v quiet
if ($LASTEXITCODE -ne 0) { throw "publishing VCableManager.exe failed ($LASTEXITCODE)" }
Write-Host "Built $out\vcable.exe and $out\VCableManager.exe"
