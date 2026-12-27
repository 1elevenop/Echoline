# HOST script. Builds and tests the manager (manager\Echoline.sln), then publishes echoline.exe
# as one self-contained file (runs on the VM without a .NET runtime) to out\tools\echoline.exe.
# Needs the .NET 8 SDK (winget install Microsoft.DotNet.SDK.8). No admin needed.
param([switch]$NoTest)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
# A shell opened before the SDK was installed may not have dotnet on PATH yet.
if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) {
    $env:PATH = [Environment]::GetEnvironmentVariable('PATH', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('PATH', 'User')
}
$sln = Join-Path $root 'manager\Echoline.sln'
if (-not $NoTest) {
    # The logger prints the reason of a failed test; -v quiet alone hides it.
    dotnet test $sln --nologo -v quiet --logger 'console;verbosity=minimal'
    if ($LASTEXITCODE -ne 0) { throw "manager tests failed ($LASTEXITCODE)" }
}
$out = Join-Path $root 'out\tools'
dotnet publish (Join-Path $root 'manager\echoline-cli\echoline.csproj') -c Release -o $out -p:ContinuousIntegrationBuild=true --nologo -v quiet
if ($LASTEXITCODE -ne 0) { throw "publishing echoline.exe failed ($LASTEXITCODE)" }
dotnet publish (Join-Path $root 'manager\Echoline.Gui\Echoline.Gui.csproj') -c Release -o $out -p:ContinuousIntegrationBuild=true --nologo -v quiet
if ($LASTEXITCODE -ne 0) { throw "publishing EcholineManager.exe failed ($LASTEXITCODE)" }
Write-Host "Built $out\echoline.exe and $out\EcholineManager.exe"
