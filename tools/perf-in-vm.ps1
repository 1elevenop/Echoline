# HOST script (elevated PowerShell on YOUR PC). Runs perf-baseline.ps1 inside the VM with 4 real
# cables, in the signed-in user's desktop. Somebody must be signed in to the VM window, and the
# Echoline app must be closed there. Adds the cables "Perf 1-3" and removes them at the end.
#
#   .\tools\perf-in-vm.ps1                                                    # the build in out\tools
#   .\tools\perf-in-vm.ps1 -Exe out\Echoline-1.2.1\EcholineManager.exe        # a released build
#   .\tools\perf-in-vm.ps1 -Exe out\Echoline-1.2.1\EcholineManager.exe,out\tools\EcholineManager.exe
#
# Report: out\perf\vm-<time>.json
#Requires -RunAsAdministrator
param([string]$VMName = 'VCable-Test', [string[]]$Exe, [int]$Runs = 5, [int]$Seconds = 15)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
if (-not $Exe) { $Exe = @(Join-Path $root 'out\tools\EcholineManager.exe') }
$cli = Join-Path $root 'out\tools\echoline.exe'
foreach ($f in @($Exe) + $cli) { if (-not (Test-Path $f)) { throw "Not found: $f (build it with tools\build-manager.ps1)." } }

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))
if ((Get-VM -Name $VMName).State -ne 'Running') { throw "Start the VM '$VMName' and sign in to it first." }
$session = New-PSSession -VMName $VMName -Credential $cred
$cables = 'Perf 1', 'Perf 2', 'Perf 3'
$added = @()
try {
    Invoke-Command -Session $session { New-Item -ItemType Directory -Force C:\vcable\perf | Out-Null }
    Copy-Item -ToSession $session -Path $cli -Destination C:\vcable\echoline.exe -Force
    Copy-Item -ToSession $session -Path "$PSScriptRoot\perf-baseline.ps1" -Destination C:\vcable\perf\perf-baseline.ps1 -Force
    Copy-Item -ToSession $session -Path "$PSScriptRoot\vm\run-interactive.ps1" -Destination C:\vcable\run-interactive.ps1 -Force
    $remote = @()
    for ($i = 0; $i -lt $Exe.Count; $i++) {
        # Each build in its own folder: the process name must stay EcholineManager.
        $dir = "C:\vcable\perf\build$i"
        Invoke-Command -Session $session -ArgumentList $dir { param($d) New-Item -ItemType Directory -Force $d | Out-Null }
        Copy-Item -ToSession $session -Path $Exe[$i] -Destination "$dir\EcholineManager.exe" -Force
        $remote += "$dir\EcholineManager.exe"
    }
    foreach ($c in $cables) {
        $r = Invoke-Command -Session $session -ArgumentList $c { param($c) $t = & C:\vcable\echoline.exe add $c 2>&1 | Out-String; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } }
        if ($r.Rc -notin 0, 3) { throw "Adding '$c' failed: $($r.Text)" }
        $added += $c
    }
    Start-Sleep 10        # Windows builds the endpoints
    $cmd = "-NoProfile -ExecutionPolicy Bypass -Command `"& C:\vcable\perf\perf-baseline.ps1 -Exe $($remote -join ',') -Runs $Runs -Seconds $Seconds -OutFile C:\vcable\perf\result.json`""
    $r = Invoke-Command -Session $session -ArgumentList $cmd, $user {
        param($a, $u)
        Remove-Item C:\vcable\perf\result.json -ErrorAction SilentlyContinue
        # Called directly: Windows PowerShell loses the quotes in $a when it starts another powershell.exe.
        Set-ExecutionPolicy -Scope Process Bypass -Force
        $t = & C:\vcable\run-interactive.ps1 -Exe powershell.exe -Arguments $a -User $u 2>&1 | Out-String
        [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t; Done = (Test-Path C:\vcable\perf\result.json) }
    }
    Write-Host $r.Text
    if ($r.Rc -ne 0 -or -not $r.Done) { throw "The measurement failed in the VM (exit code $($r.Rc))." }
    New-Item -ItemType Directory -Force "$root\out\perf" | Out-Null
    $out = "$root\out\perf\vm-{0:yyyyMMdd-HHmmss}.json" -f (Get-Date)
    Copy-Item -FromSession $session -Path C:\vcable\perf\result.json -Destination $out
    Write-Host "Copied to $out"
}
finally {
    foreach ($c in $added) {
        $t = Invoke-Command -Session $session -ArgumentList $c { param($c) $t = & C:\vcable\echoline.exe remove $c 2>&1 | Out-String; if ($LASTEXITCODE -notin 0, 3) { $t } }
        if ($t) { Write-Host "Could not remove '$c': $t" -ForegroundColor Yellow }
    }
    Remove-PSSession $session -ErrorAction SilentlyContinue
}
