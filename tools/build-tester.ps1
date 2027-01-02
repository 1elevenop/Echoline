# HOST script. Builds the loopback tester tests\vm\echoline_test.cpp -> out\tools\echoline_test.exe
# and the pause probe tests\vm\pause_probe.cpp -> out\tools\pause_probe.exe (static CRT, so it runs in the VM without extra runtimes). No admin needed.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -products * -latest -version '[17.0,18.0)' -property installationPath
$vcvars = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
$out = Join-Path $root 'out\tools'
New-Item -ItemType Directory -Force $out | Out-Null
foreach ($name in 'echoline_test', 'pause_probe') {
    $src = Join-Path $root "tests\vm\$name.cpp"
    cmd /c "`"$vcvars`" >nul 2>nul && cl /nologo /W4 /WX /EHsc /O2 /MT `"$src`" /Fe:`"$out\$name.exe`" /Fo:`"$out\\`""
    if ($LASTEXITCODE -ne 0) { throw "Building $name.exe failed ($LASTEXITCODE)" }
    Write-Host "Built $out\$name.exe"
}
