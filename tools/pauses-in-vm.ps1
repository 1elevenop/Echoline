# HOST script (elevated PowerShell on YOUR PC). Finds out why the test VM pauses. Changes no settings.
# Runs tests\vm\pause_probe.cpp in the VM and on this PC, and lists which programs use the processors.
#
#   .\tools\pauses-in-vm.ps1 [-Seconds 15] [-Label quiet] [-BusyThreads N] [-Trace]
#
#   -BusyThreads N  also loads this PC with N normal-priority busy threads (to see if the pauses grow)
#   -Trace          also records a host CPU trace while processor 0 of the VM is kept busy (out\vm\pauses-<Label>.etl)
#
# Report: out\vm\last-pauses-<Label>.txt
#Requires -RunAsAdministrator
param([string]$VMName = 'VCable-Test', [ValidateRange(5, 600)][int]$Seconds = 15,
      [ValidatePattern('^[\w-]+$')][string]$Label = 'normal', [ValidateRange(0, 64)][int]$BusyThreads = 0, [switch]$Trace)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
$probe = "$root\out\tools\pause_probe.exe"
if (-not (Test-Path $probe)) { throw "Not found: $probe (run tools\build-tester.ps1 first)." }
$vm = Get-VM -Name $VMName
if ($vm.State -ne 'Running') { throw "Start the VM '$VMName' first." }

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))

$report = Join-Path $root "out\vm\last-pauses-$Label.txt"
Set-Content $report "Pauses, label '$Label', $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $BusyThreads busy threads"
function Write-Report($text) { $text = ($text | Out-String).TrimEnd(); Write-Host $text; Add-Content $report $text }

$session = New-PSSession -VMName $VMName -Credential $cred
$busy = @()
$tracing = $false
try {
    Copy-Item -ToSession $session -Path $probe -Destination C:\vcable\pause_probe.exe -Force
    Write-Report ($vm | Format-List ProcessorCount, MemoryAssigned, DynamicMemoryEnabled, Uptime, Version)
    Write-Report (Get-VMProcessor -VMName $VMName | Format-List Count, Reserve, Maximum, RelativeWeight, HwThreadCountPerCore)
    Write-Report (Get-VM | Format-Table Name, State, ProcessorCount, CPUUsage)

    for ($i = 0; $i -lt $BusyThreads; $i++) {
        $busy += Start-Process pwsh -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-Command', "`$e=(Get-Date).AddSeconds($($Seconds + 60)); while ((Get-Date) -lt `$e) { for (`$k=0; `$k -lt 1000000; `$k++) {} }"
    }
    if ($busy) { Start-Sleep 2 }

    # The timer probe in the VM and on this PC at the same time; meanwhile this PC's programs are measured.
    $before = @{}
    Get-Process | ForEach-Object { $before[$_.Id] = $_.TotalProcessorTime.TotalSeconds }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $hostOut = Join-Path $root "out\vm\pauses-host-$Label.txt"
    $hostProbe = Start-Process $probe -ArgumentList 'timer', $Seconds -PassThru -WindowStyle Hidden -RedirectStandardOutput $hostOut
    $r = Invoke-Command -Session $session -ArgumentList $Seconds { param($s) & C:\vcable\pause_probe.exe timer $s 2>&1 }
    $elapsed = $clock.Elapsed.TotalSeconds
    $hostProbe.WaitForExit()
    Write-Report "`nIN THE VM:`n$($r | Out-String)"
    Write-Report "ON THIS PC at the same time:`n$(Get-Content $hostOut -Raw)"
    Remove-Item $hostOut
    $top = Get-Process | Where-Object { $before.ContainsKey($_.Id) } | ForEach-Object {
        [pscustomobject]@{ Name = $_.Name; Id = $_.Id; Priority = $_.BasePriority
            'Percent of one processor' = [math]::Round(($_.TotalProcessorTime.TotalSeconds - $before[$_.Id]) * 100 / $elapsed, 1) }
    } | Sort-Object 'Percent of one processor' -Descending | Select-Object -First 15
    Write-Report "THIS PC during that run:"
    Write-Report ($top | Format-Table)

    $count = Invoke-Command -Session $session { [Environment]::ProcessorCount }
    for ($c = 0; $c -lt $count; $c++) {
        $etl = Join-Path $root "out\vm\pauses-$Label.etl"
        if ($Trace -and $c -eq 0) {
            & wpr.exe -start CPU -filemode
            if ($LASTEXITCODE -ne 0) { throw "wpr could not start ($LASTEXITCODE). Is another trace running?" }
            $tracing = $true
        }
        $r = Invoke-Command -Session $session -ArgumentList $c { param($c) & C:\vcable\pause_probe.exe spin 10 3 $c 2>&1 }
        Write-Report "IN THE VM, processor $c kept busy:`n$($r | Out-String)"
        if ($tracing) {
            & wpr.exe -stop $etl -skipPdbGen | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "wpr could not save the trace ($LASTEXITCODE)." }
            $tracing = $false
            Write-Report "Trace of this PC during that run: $etl"
        }
    }
}
catch { Write-Report "ERROR: $_"; throw }
finally {
    if ($tracing) { & wpr.exe -cancel | Out-Null }
    $busy | Stop-Process -Force -ErrorAction SilentlyContinue
    Remove-PSSession $session -ErrorAction SilentlyContinue
}
Write-Host "Report: $report"
