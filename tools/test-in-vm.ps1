# HOST script (elevated PowerShell on YOUR PC). Runs the loopback test INSIDE the VM and
# prints the result here: plays a numbered test signal into the cable's Input, records its
# Output, and checks bit-exactness, dropouts, silence and latency.
#
#   .\tools\test-in-vm.ps1                  # 30-second test
#   .\tools\test-in-vm.ps1 -Seconds 600     # 10-minute soak test
#   .\tools\test-in-vm.ps1 -Exclusive       # exclusive mode: Windows mixer bypassed, driver alone
#
# If audio can't be opened from this remote session, the script tells you the one
# command to run in the VM window instead.
#Requires -RunAsAdministrator
param(
    [string]$VMName = 'VCable-Test',
    [int]$Seconds = 30,
    [switch]$Exclusive
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V

& (Join-Path $PSScriptRoot 'build-tester.ps1')
$exe = Join-Path $root 'out\tools\echoline_test.exe'

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))

if ((Get-VM -Name $VMName).State -ne 'Running') { Write-Host "Starting VM..."; Start-VM -Name $VMName }
$session = $null
$deadline = (Get-Date).AddMinutes(10)
while (-not $session) {
    try { $session = New-PSSession -VMName $VMName -Credential $cred -ErrorAction Stop }
    catch {
        if ((Get-Date) -gt $deadline) { throw "Could not connect to '$VMName': $($_.Exception.Message)" }
        Start-Sleep -Seconds 10
    }
}
try {
    Invoke-Command -Session $session {
        New-Item -ItemType Directory -Force C:\vcable | Out-Null
        Get-Process echoline_test -ErrorAction SilentlyContinue | Stop-Process -Force   # leftover from an interrupted run
    }
    Copy-Item -ToSession $session -Path $exe -Destination 'C:\vcable\echoline_test.exe' -Force
    Write-Host "Running the loopback test in '$VMName' ($Seconds s)...`n" -ForegroundColor Cyan
    # Return the report as text: Out-Host inside a remote session prints in the VM, not here.
    $testArgs = @('--seconds', "$Seconds")
    if ($Exclusive) { $testArgs += '--exclusive' }
    $res = Invoke-Command -Session $session -ArgumentList (,$testArgs) -ScriptBlock {
        param($testArgs)
        $text = & C:\vcable\echoline_test.exe @testArgs 2>&1 | Out-String
        [pscustomobject]@{ Text = $text; Rc = $LASTEXITCODE }
    }
    Write-Host $res.Text
    $rc = $res.Rc
    $res.Text | Set-Content (Join-Path $root 'out\vm\last-loopback-report.txt')
}
finally { Remove-PSSession $session -ErrorAction SilentlyContinue }

switch ($rc) {
    0 { Write-Host "`nLoopback test PASSED." -ForegroundColor Green }
    1 { Write-Host "`nLoopback test FAILED - paste the output above to Claude." -ForegroundColor Red }
    default {
        Write-Host "`nThe test could not open audio from this remote session." -ForegroundColor Yellow
        Write-Host "Run it in the VM window instead (Start -> 'cmd' -> Enter):"
        Write-Host "  C:\vcable\echoline_test.exe $($testArgs -join ' ')"
    }
}
