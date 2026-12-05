# HOST script (elevated PowerShell on YOUR PC). Records the driver's WPP trace inside the VM
# while a short loopback test runs, copies the trace back and decodes it with the driver PDB.
#
#   .\tools\trace-in-vm.ps1                 # 5 s exclusive loopback, Debug PDB
#   .\tools\trace-in-vm.ps1 -Seconds 0      # just record until you press Enter (do things in the VM)
#
# Provider: {57e62192-4086-4873-b2ae-9b602c0f6db6} (driver\Source\Inc\trace.h), all flags, verbose.
# Output:   out\vm\last-trace.txt  (decoded)   out\vm\last-trace.etl  (raw)
# The PDB must match the driver installed in the VM (run install-in-vm.ps1 after building).
#Requires -RunAsAdministrator
param(
    [string]$VMName = 'VCable-Test',
    [int]$Seconds = 5,
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Debug'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
$guid = '{57e62192-4086-4873-b2ae-9b602c0f6db6}'
$pdb = Join-Path $root "driver\Source\Main\x64\$Configuration\echoline.pdb"
$tracefmt = Get-ChildItem (Join-Path $root 'packages') -Recurse -Filter tracefmt.exe | Where-Object FullName -match '\\x64\\' | Select-Object -First 1
if (-not (Test-Path $pdb)) { throw "PDB not found: $pdb (build first)" }
if (-not $tracefmt) { throw "tracefmt.exe not found under packages\ (run .\build.ps1 once to restore the SDK package)" }

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))
if ((Get-VM -Name $VMName).State -ne 'Running') { Write-Host "Starting VM..."; Start-VM -Name $VMName }
$session = New-PSSession -VMName $VMName -Credential $cred
$outDir = Join-Path $root 'out\vm'
$etl = Join-Path $outDir 'last-trace.etl'
$txt = Join-Path $outDir 'last-trace.txt'
try {
    Invoke-Command -Session $session -ArgumentList $guid {
        param($g)
        logman stop echoline -ets 2>$null | Out-Null
        Remove-Item C:\vcable\echoline.etl -ErrorAction SilentlyContinue
        $o = logman create trace echoline -p $g 0xFFFFFFFF 5 -o C:\vcable\echoline.etl -ets 2>&1 | Out-String
        if ($LASTEXITCODE -ne 0) { throw "logman failed: $o" }
    }
    Write-Host "Tracing in '$VMName'." -ForegroundColor Cyan
    if ($Seconds -gt 0) {
        Write-Host "Running a $Seconds s exclusive loopback..."
        $r = Invoke-Command -Session $session -ArgumentList $Seconds { param($s) & C:\vcable\echoline_test.exe --seconds $s --exclusive 2>&1 | Select-String 'RESULT' | Out-String }
        Write-Host $r.Trim()
    }
    else { Read-Host "Do what you want to trace in the VM, then press Enter here" | Out-Null }
    Invoke-Command -Session $session { logman stop echoline -ets | Out-Null }
    Copy-Item -FromSession $session -Path C:\vcable\echoline.etl -Destination $etl -Force
}
finally { Remove-PSSession $session -ErrorAction SilentlyContinue }

$tmf = Join-Path $env:TEMP 'echoline-tmf'
Remove-Item $tmf -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $tmf | Out-Null
& (Join-Path $tracefmt.DirectoryName 'tracepdb.exe') -f $pdb -p $tmf | Out-Null
& $tracefmt.FullName $etl -p $tmf -o $txt -nosummary | Out-Null
if (-not (Test-Path $txt)) { throw "tracefmt produced no output" }
$lines = Get-Content $txt | Where-Object { $_ -match '\S' }
Write-Host "`n$(@($lines).Count) trace lines -> $txt`n"
$lines | Select-Object -Last 30 | ForEach-Object { Write-Host $_ }
