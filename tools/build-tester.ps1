# HOST script. Builds the loopback tester tests\vm\vcable_test.cpp -> out\tools\vcable_test.exe
# (static CRT, so it runs in the VM without extra runtimes). No admin needed.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -products * -latest -version '[17.0,18.0)' -property installationPath
$vcvars = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
$out = Join-Path $root 'out\tools'
New-Item -ItemType Directory -Force $out | Out-Null
$src = Join-Path $root 'tests\vm\vcable_test.cpp'
cmd /c "`"$vcvars`" >nul 2>nul && cl /nologo /W4 /WX /EHsc /O2 /MT `"$src`" /Fe:`"$out\vcable_test.exe`" /Fo:`"$out\\`""
if ($LASTEXITCODE -ne 0) { throw "Building vcable_test.exe failed ($LASTEXITCODE)" }
Write-Host "Built $out\vcable_test.exe"
