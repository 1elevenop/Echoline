# HOST script (elevated PowerShell on YOUR PC). M6 check: sets the VM's first cable to each
# format in turn (Device Parameters + device restart), checks that Windows reports that exact
# device format on both endpoints, and runs an exclusive bit-exact loopback in it.
# Ends with the cable back on 48000 Hz / 16-bit / 2 ch.
#
#   .\tools\formats-in-vm.ps1                       # the full matrix
#   .\tools\formats-in-vm.ps1 -Formats '96000/24/2','44100/32/8'
# Report: out\vm\last-formats-report.txt
#Requires -RunAsAdministrator
param(
    [string]$VMName = 'VCable-Test',
    [string[]]$Formats = @(
        '48000/16/2', '44100/16/2', '96000/16/2', '192000/16/2',
        '48000/24/2', '48000/16/1', '48000/16/4', '48000/16/6', '48000/16/8',
        '44100/24/6', '96000/24/8', '192000/24/8', '192000/24/1',
        '48000/32/2', '44100/32/1', '96000/32/6', '192000/32/8'),
    [int]$Seconds = 5
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
& (Join-Path $PSScriptRoot 'build-tester.ps1')

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))
$session = New-PSSession -VMName $VMName -Credential $cred
$report = New-Object System.Collections.Generic.List[string]
$rows = @()

# Sets the first cable's format and restarts it; returns its instance ID.
$setFormat = {
    param($rate, $bits, $ch)
    $d = @(Get-PnpDevice -PresentOnly | Where-Object { $_.HardwareID -contains 'ROOT\VirtualAudioCable' } | Sort-Object InstanceId)[0]
    $k = "HKLM:\SYSTEM\CurrentControlSet\Enum\$($d.InstanceId)\Device Parameters"
    New-ItemProperty $k -Name SampleRate -Value $rate -PropertyType DWord -Force | Out-Null
    New-ItemProperty $k -Name BitsPerSample -Value $bits -PropertyType DWord -Force | Out-Null
    New-ItemProperty $k -Name Channels -Value $ch -PropertyType DWord -Force | Out-Null
    Disable-PnpDevice -InstanceId $d.InstanceId -Confirm:$false; Start-Sleep 1
    Enable-PnpDevice -InstanceId $d.InstanceId -Confirm:$false
    for ($i = 0; $i -lt 20; $i++) {
        Start-Sleep 1
        $ok = @(Get-PnpDevice -Class AudioEndpoint -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.Status -eq 'OK' -and $_.FriendlyName -match '^(Input|Output) \(' }).Count -ge 2
        if ($ok) { break }
    }
    $d.InstanceId
}

try {
    Copy-Item -ToSession $session -Path (Join-Path $root 'out\tools\echoline_test.exe') -Destination C:\vcable\echoline_test.exe -Force
    foreach ($fmt in $Formats) {
        $rate, $bits, $ch = $fmt -split '/' | ForEach-Object { [int]$_ }
        $id = Invoke-Command -Session $session -ScriptBlock $setFormat -ArgumentList $rate, $bits, $ch
        $r = Invoke-Command -Session $session -ArgumentList $Seconds, $id {
            param($s, $id) $t = & C:\vcable\echoline_test.exe --seconds $s --exclusive --sync-format --device $id 2>&1 | Out-String; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t }
        }
        $report.Add("==== $fmt (rc=$($r.Rc))`n$($r.Text)")
        $devFmt = ($r.Text -split "`n" | Where-Object { $_ -match 'Playback device format' }) -replace '^.*:\s*', '' | Select-Object -First 1
        $lat = if ($r.Text -match 'Latency \(Input -> Output\)\s*:\s*([\d.]+) ms') { "$($Matches[1]) ms" } else { '-' }
        # Windows must now report the cable's format on both endpoints (24-bit = 32-bit container).
        $want = '{0} Hz, {1}, {2} ch' -f $rate, $(if ($bits -eq 16) { '16-bit PCM' } elseif ($bits -eq 24) { '32-bit PCM' } else { '32-bit float' }), $ch
        $devFmts = @($r.Text -split "`n" | Where-Object { $_ -match '(Playback|Recording) device format' } | ForEach-Object { ($_ -replace '^.*:\s*', '').Trim() })
        $pass = $r.Rc -eq 0 -and $devFmts.Count -eq 2 -and @($devFmts | Where-Object { $_ -ne $want }).Count -eq 0
        $rows += [pscustomobject]@{ Format = $fmt; Result = $(if ($pass) { 'PASS' } else { 'FAIL' }); WindowsDeviceFormat = "$devFmt".Trim(); Latency = $lat }
        Write-Host ("  {0,-12} {1}  {2}  {3}" -f $fmt, $(if ($pass) { 'PASS' } else { 'FAIL' }), "$devFmt".Trim(), $lat) -ForegroundColor $(if ($pass) { 'Green' } else { 'Red' })
    }
}
finally {
    try { Invoke-Command -Session $session -ScriptBlock $setFormat -ArgumentList 48000, 16, 2 | Out-Null; Invoke-Command -Session $session { & C:\vcable\echoline_test.exe --seconds 3 --exclusive --sync-format 2>&1 | Out-Null }   <# also Windows' cached device format, back to 48000/16/2 #> } catch { Write-Host "  could not reset the format: $($_.Exception.Message)" -ForegroundColor Red }
    Remove-PSSession $session -ErrorAction SilentlyContinue
}
$table = $rows | Format-Table -AutoSize | Out-String
($table + "`n" + ($report -join "`n")) | Set-Content (Join-Path $root 'out\vm\last-formats-report.txt')
$failed = @($rows | Where-Object Result -ne 'PASS').Count
if ($failed) { Write-Host "`nFORMATS RESULT: FAIL ($failed of $($rows.Count))" -ForegroundColor Red; exit 1 }
Write-Host "`nFORMATS RESULT: PASS ($($rows.Count) formats, bit-exact)" -ForegroundColor Green
