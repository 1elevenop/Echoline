# HOST script (elevated PowerShell on YOUR PC). Measures Input -> Output latency of the cable
# inside the VM, several runs each in shared and exclusive mode, and prints min / median / max.
#
#   .\tools\latency-in-vm.ps1              # 5 runs per mode, 5 s each
#   .\tools\latency-in-vm.ps1 -Runs 10
#   .\tools\latency-in-vm.ps1 -PeriodMs 3   # exclusive at a 3 ms device period (M7)
#
# Method: echoline_test.exe plays a signal in which every frame is unique and timestamps it
# twice: when frame 0 left the playback stream (IAudioClock position + QPC) and when the
# same frame arrived in a capture packet (packet QPC). This is a frame-exact version of the
# classic click-loopback test. A run with lost, repeated or changed audio is discarded. In shared
# mode the Windows mixer may change a sample by 1 step (16 bits) and fades the first 10 ms in.
# Report: out\vm\last-latency-report.txt
#Requires -RunAsAdministrator
param(
    [string]$VMName = 'VCable-Test',
    [int]$Runs = 5,
    [int]$Seconds = 5,
    [double]$PeriodMs = 0        # exclusive mode only; 0 = the device's default period
)
$ErrorActionPreference = 'Stop'
if ($args) { throw "Unknown option: $args" }
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V

& (Join-Path $PSScriptRoot 'build-tester.ps1')
$exe = Join-Path $root 'out\tools\echoline_test.exe'

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))

if ((Get-VM -Name $VMName).State -ne 'Running') { Write-Host "Starting VM..."; Start-VM -Name $VMName }
$session = New-PSSession -VMName $VMName -Credential $cred
$rows = @()
$log = @()
try {
    Copy-Item -ToSession $session -Path $exe -Destination 'C:\vcable\echoline_test.exe' -Force
    foreach ($mode in 'shared', 'exclusive') {
        for ($i = 1; $i -le $Runs; $i++) {
            $testArgs = @('--seconds', "$Seconds")
            if ($mode -eq 'exclusive') { $testArgs += '--exclusive'; if ($PeriodMs -gt 0) { $testArgs += '--period-ms', $PeriodMs.ToString([Globalization.CultureInfo]::InvariantCulture) } }
            $r = Invoke-Command -Session $session -ArgumentList (,$testArgs) -ScriptBlock {
                param($a) $t = & C:\vcable\echoline_test.exe @a 2>&1 | Out-String; [pscustomobject]@{ Text = $t; Rc = $LASTEXITCODE }
            }
            $log += "==== $mode run $i (rc=$($r.Rc))`n$($r.Text)"
            $ms = if ($r.Text -match 'Latency \(Input -> Output\)\s*:\s*([\d.]+) ms') { [double]$Matches[1] } else { $null }
            $ok = $r.Rc -eq 0 -and $null -ne $ms
            Write-Host ("  {0,-9} run {1}: {2}" -f $mode, $i, $(if ($ok) { "$ms ms" } else { "discarded (rc=$($r.Rc))" }))
            if ($ok) { $rows += [pscustomobject]@{ Mode = $mode; Ms = $ms } }
        }
    }
}
finally { Remove-PSSession $session -ErrorAction SilentlyContinue }

function Median($v) { $s = @($v | Sort-Object); $n = $s.Count; if ($n % 2) { $s[($n - 1) / 2] } else { ($s[$n / 2 - 1] + $s[$n / 2]) / 2 } }
$table = foreach ($mode in 'shared', 'exclusive') {
    $v = @($rows | Where-Object Mode -eq $mode | ForEach-Object Ms)
    if ($v.Count -eq 0) { [pscustomobject]@{ Mode = $mode; Runs = 0; MinMs = '-'; MedianMs = '-'; MaxMs = '-' }; continue }
    [pscustomobject]@{ Mode = $mode; Runs = $v.Count
        MinMs = ($v | Measure-Object -Minimum).Minimum; MedianMs = Median $v; MaxMs = ($v | Measure-Object -Maximum).Maximum }
}
$text = "Cable latency, Input -> Output (Windows audio engine + driver), $Seconds s per run, exclusive period $(if ($PeriodMs -gt 0) { "$PeriodMs ms" } else { 'default' })`n" + ($table | Format-Table -AutoSize | Out-String)
Write-Host "`n$text"
($text + "`n" + ($log -join "`n")) | Set-Content (Join-Path $root 'out\vm\last-latency-report.txt')
if (@($rows).Count -lt 2 * $Runs) { Write-Host "Some runs were discarded; see out\vm\last-latency-report.txt" -ForegroundColor Yellow; exit 1 }
