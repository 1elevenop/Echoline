# HOST script (elevated PowerShell on YOUR PC). M11 check: the mixer engine with real cables inside
# the VM (tools\vm\engine-check.ps1). Somebody must be signed in to the VM window, because Windows
# gives sound only to that desktop. The driver must already be in the VM (install-in-vm.ps1).
# Adds the cables "Eng A" and "Eng B" and removes them at the end. Nothing is installed on this PC.
#
#   .\tools\engine-in-vm.ps1 [-Seconds 60]
#   .\tools\engine-in-vm.ps1 -Endurance   # four 15-minute runs, exclusive A1 at 128 frames under load
#
# Report: out\vm\last-engine-report.txt
#Requires -RunAsAdministrator
[CmdletBinding(DefaultParameterSetName = 'Routing')]
param([string]$VMName = 'VCable-Test',
      [Parameter(ParameterSetName = 'Routing')][ValidateRange(5, 1194)][int]$Seconds = 15,
      [Parameter(ParameterSetName = 'Endurance', Mandatory)][switch]$Endurance)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
& (Join-Path $PSScriptRoot 'build-tester.ps1')
$files = "$root\out\tools\echoline-engine.exe", "$root\out\tools\echoline.exe", "$root\out\tools\echoline_test.exe",
         "$PSScriptRoot\vm\engine-check.ps1", "$PSScriptRoot\vm\run-interactive.ps1"
foreach ($f in $files) { if (-not (Test-Path $f)) { throw "Not found: $f (run tools\build-engine.ps1 and tools\build-manager.ps1 first)." } }

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))
if ((Get-VM -Name $VMName).State -ne 'Running') { throw "Start the VM '$VMName' and sign in to it first." }
$session = New-PSSession -VMName $VMName -Credential $cred
$added = @()
$rc = 1
try {
    foreach ($f in $files) { Copy-Item -ToSession $session -Path $f -Destination "C:\vcable\$(Split-Path $f -Leaf)" -Force }
    foreach ($c in 'Eng A', 'Eng B') {
        # The tester plays into Eng A next to the engine (shared mode), and does that only on 16-bit cables.
        $format = if ($c -eq 'Eng A') { '--bits', '16', '--ch', '2' } else { '--bits', '32', '--ch', '8' }
        $r = Invoke-Command -Session $session -ArgumentList $c, $format { param($c, $f) $t = & C:\vcable\echoline.exe add $c --rate 48000 @f 2>&1 | Out-String; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } }
        if ($r.Rc -notin 0, 3) { throw "Adding '$c' failed: $($r.Text)" }
        $added += $c
        if ($c -eq 'Eng A' -and $r.Text -match '\((ROOT\\[^)]+)\)') { $id = $Matches[1] }
    }
    if (-not $id) { throw 'The new cable has no device ID.' }
    Start-Sleep 10        # Windows builds the endpoints
    $options = if ($Endurance) { '-Endurance' } else { "-Seconds $Seconds" }
    $limit = if ($Endurance) { 3900 } else { 200 + 5 * $Seconds }
    $cmd = "-NoProfile -ExecutionPolicy Bypass -Command `"`$env:ENG_A_ID='$id'; & C:\vcable\engine-check.ps1 $options; exit `$LASTEXITCODE`""
    $r = Invoke-Command -Session $session -ArgumentList $cmd, $user, $limit {
        param($a, $u, $limit)
        # Called directly: Windows PowerShell loses the quotes in $a when it starts another powershell.exe.
        Set-ExecutionPolicy -Scope Process Bypass -Force
        $t = & C:\vcable\run-interactive.ps1 -Exe powershell.exe -Arguments $a -User $u -TimeoutSeconds $limit 2>&1 | Out-String
        [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t }
    }
    $rc = $r.Rc
    Write-Host $r.Text
    $r.Text | Set-Content (Join-Path $root 'out\vm\last-engine-report.txt')
}
finally {
    foreach ($c in $added) {
        $t = Invoke-Command -Session $session -ArgumentList $c { param($c) $t = & C:\vcable\echoline.exe remove $c 2>&1 | Out-String; if ($LASTEXITCODE -notin 0, 3) { $t } }
        if ($t) { Write-Host "Could not remove '$c': $t" -ForegroundColor Yellow }
    }
    Remove-PSSession $session -ErrorAction SilentlyContinue
}
exit $rc
