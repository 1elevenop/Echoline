# HOST script (elevated PowerShell on YOUR PC). Runs every check that needs this PC but no person:
# builds, app speed, the audio engine on the real sound device, and the VM measurements.
# A step that fails does not stop the others. Installs no driver on this PC.
#
#   .\tools\pc-checks.ps1            # everything
#   .\tools\pc-checks.ps1 -OnlyVM    # build here, test only in the VM
#   .\tools\pc-checks.ps1 -NoVM      # only this PC
#
# Without -OnlyVM, app windows open and close on this PC, and its sound device is taken for a few
# seconds (the engine plays only silence). The VM steps "vm-engine" and "vm-app-speed" need somebody
# signed in to the VM window.
# Report: out\pc-report\summary.txt, and one log per step next to it.
#Requires -RunAsAdministrator
param([switch]$NoVM, [switch]$OnlyVM, [string]$VMName = 'VCable-Test')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out = Join-Path $root 'out\pc-report'
New-Item -ItemType Directory -Force $out | Out-Null
Get-ChildItem $out -File | Where-Object Extension -in '.txt', '.log', '.ps1' | Remove-Item
$summary = New-Object System.Collections.Generic.List[string]
$summary.Add("Echoline PC checks, commit $(& git -C $root rev-parse --short HEAD), $(Get-Date -Format 'yyyy-MM-dd HH:mm')")

function Note([string]$line) { $summary.Add($line); Write-Host $line; $summary | Set-Content (Join-Path $out 'summary.txt') -Encoding UTF8 }

# Runs a piece of PowerShell in its own process with a time limit. True when it succeeded.
function Step([string]$name, [int]$minutes, [string]$code) {
    $file = Join-Path $out "$name.ps1"
    "`$ErrorActionPreference = 'Stop'`r`nSet-Location '$root'`r`n$code`r`nexit `$LASTEXITCODE" | Set-Content $file -Encoding UTF8
    Write-Host "`n== $name (at most $minutes min)"
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process powershell.exe -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$file`"" -PassThru -NoNewWindow `
        -RedirectStandardOutput (Join-Path $out "$name.log") -RedirectStandardError (Join-Path $out "$name.errors.log")
    $null = $p.Handle       # without this, ExitCode stays empty
    $done = $p.WaitForExit($minutes * 60000)
    if (-not $done) { & taskkill /PID $p.Id /T /F 2>$null | Out-Null }
    $ok = $done -and $p.ExitCode -eq 0
    $result = if ($ok) { 'PASS' } elseif ($done) { "FAIL (exit code $($p.ExitCode))" } else { 'FAIL (time limit)' }
    Note ("{0,-14} {1}, {2:0} s" -f $name, $result, $clock.Elapsed.TotalSeconds)
    $ok
}

# The released app, to compare with.
$old = Join-Path $root 'out\Echoline-1.2.1\EcholineManager.exe'
if (-not (Test-Path $old)) {
    $null = Step 'get-1.2.1' 10 @'
$zip = 'out\Echoline-1.2.1.zip'
[Net.ServicePointManager]::SecurityProtocol = 'Tls12'
if (-not (Test-Path $zip)) { Invoke-WebRequest https://github.com/1elevenop/Echoline/releases/download/v1.2.1/Echoline-1.2.1.zip -OutFile $zip -UseBasicParsing }
Expand-Archive $zip out\pc-report\old -Force
$LASTEXITCODE = 0
'@
    $found = Get-ChildItem (Join-Path $out 'old') -Recurse -Filter EcholineManager.exe -ErrorAction SilentlyContinue | Select-Object -First 1
    $old = if ($found) { $found.FullName } else { $null }
}
$new = Join-Path $root 'out\tools\EcholineManager.exe'

$app = Step 'build-app' 20 '.\tools\build-manager.ps1'
$engine = $false
if (Get-Command cargo -ErrorAction SilentlyContinue) { $engine = Step 'build-engine' 30 '.\tools\build-engine.ps1' }
else { Note 'build-engine   SKIPPED: Rust is not installed (winget install Rustlang.Rustup, then a new window)' }

if ($engine -and -not $OnlyVM) {
    $null = Step 'client-engine' 10 @'
$env:ECHOLINE_ENGINE = (Resolve-Path out\tools\echoline-engine.exe).Path
dotnet test manager\Echoline.Tests --nologo --filter "FullyQualifiedName~EngineClient"
'@
    $null = Step 'sound' 10 @'
$env:ECHOLINE_SOUND_TEST = '1'
Set-Location engine
cargo test -p echoline-engine --release --locked --test program sound -- --nocapture
'@
}

if ($OnlyVM) { Note 'this PC        SKIPPED: -OnlyVM' }
elseif (Get-Process EcholineManager -ErrorAction SilentlyContinue) { Note 'app-speed      SKIPPED: Echoline is open. Close it (tray icon > Exit) and run this again.' }
elseif ($app -and $old) { $null = Step 'app-speed' 15 ".\tools\perf-baseline.ps1 -Exe '$old', '$old', '$new' -Preview; `$LASTEXITCODE = 0" }
else { Note 'app-speed      SKIPPED: a build is missing' }

if ($NoVM) { Note 'VM             SKIPPED: -NoVM' }
else {
    $vm = Get-VM -Name $VMName -ErrorAction SilentlyContinue
    if (-not $vm) { Note "VM             SKIPPED: there is no VM named $VMName" }
    else {
        if ($vm.State -ne 'Running') { Start-VM -Name $VMName; Write-Host 'Starting the VM...'; Start-Sleep 90 }
        if ($engine) { $null = Step 'vm-engine' 15 ".\tools\engine-in-vm.ps1 -VMName '$VMName'" }
        $null = Step 'vm-latency' 20 ".\tools\latency-in-vm.ps1 -VMName '$VMName'"
        $null = Step 'vm-latency-3ms' 20 ".\tools\latency-in-vm.ps1 -VMName '$VMName' -PeriodMs 3"
        if ($app -and $old) { $null = Step 'vm-app-speed' 25 ".\tools\perf-in-vm.ps1 -VMName '$VMName' -Exe '$old', '$new'; `$LASTEXITCODE = 0" }
    }
}

# The numbers, so that summary.txt alone tells the result.
foreach ($name in 'sound', 'app-speed', 'vm-engine', 'vm-latency', 'vm-latency-3ms', 'vm-app-speed') {
    $log = Join-Path $out "$name.log"
    if (Test-Path $log) { Note "`n---- $name"; Get-Content $log | Select-Object -Last 60 | ForEach-Object { Note $_ } }
}
Write-Host "`nDone. Report: $out\summary.txt"
