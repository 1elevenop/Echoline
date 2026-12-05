# HOST script (elevated PowerShell on YOUR PC). M3 check: several cables at once in the VM.
#
#   .\tools\multicable-in-vm.ps1              # 3 cables
#   .\tools\multicable-in-vm.ps1 -Count 4 -KeepCables
#
# 1. Makes sure exactly -Count cable devnodes exist (adds or removes ROOT\VirtualAudioCable
#    devnodes) and names them VC1..VCn through Device Parameters\CableName.
# 2. Starts an exclusive loopback test on every cable, each 3 s after the previous one.
#    Each test first records 2 s of idle cable, which then falls while the earlier cables
#    are already playing: any cross-talk between cables shows up as "idle silence FAIL" or
#    as corrupted frames.
# 3. Unless -KeepCables, goes back to one cable, so the single-cable scripts work again.
# Report: out\vm\last-multicable-report.txt
#Requires -RunAsAdministrator
param(
    [string]$VMName = 'VCable-Test',
    [ValidateRange(2, 16)][int]$Count = 3,
    [int]$Seconds = 20,
    # Optional per-cable formats 'rate/bits/channels' (cable 1 first); others keep 48000/16/2.
    [string[]]$Formats = @(),
    [switch]$KeepCables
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
$session = New-PSSession -VMName $VMName -Credential $cred

# Brings the VM to exactly $n cables named VC1..VCn (or leaves names alone with -NoNames).
$setCables = {
    param($n, $names, $formats)
    Set-Location C:\vcable
    $hwid = 'ROOT\VirtualAudioCable'
    $list = { @(Get-PnpDevice -PresentOnly | Where-Object { $_.HardwareID -contains $hwid } | Sort-Object InstanceId) }
    while ((& $list).Count -lt $n) { .\devcon.exe install .\package\echoline.inf $hwid | Out-Null; Start-Sleep 2 }
    while ((& $list).Count -gt $n) { $last = (& $list)[-1].InstanceId; .\devcon.exe remove "@$last" | Out-Null; Start-Sleep 2 }
    $i = 0
    foreach ($d in & $list) {
        $i++
        $k = "HKLM:\SYSTEM\CurrentControlSet\Enum\$($d.InstanceId)\Device Parameters"
        $fmt = if ($formats -and $i -le $formats.Count) { $formats[$i - 1] } else { '48000/16/2' }
        $rate, $bits, $ch = $fmt -split '/' | ForEach-Object { [int]$_ }
        $p = Get-ItemProperty $k -ErrorAction SilentlyContinue
        $fmtChanged = $p.SampleRate -ne $rate -or $p.BitsPerSample -ne $bits -or $p.Channels -ne $ch
        New-ItemProperty $k -Name SampleRate -Value $rate -PropertyType DWord -Force | Out-Null
        New-ItemProperty $k -Name BitsPerSample -Value $bits -PropertyType DWord -Force | Out-Null
        New-ItemProperty $k -Name Channels -Value $ch -PropertyType DWord -Force | Out-Null
        $want = if ($names) { "VC$i" } else { $null }
        $have = (Get-ItemProperty $k -ErrorAction SilentlyContinue).CableName
        if ($want -ne $have -or $fmtChanged) {
            if ($want) { New-ItemProperty $k -Name CableName -Value $want -PropertyType String -Force | Out-Null }
            else { Remove-ItemProperty $k -Name CableName -ErrorAction SilentlyContinue }
            Disable-PnpDevice -InstanceId $d.InstanceId -Confirm:$false; Start-Sleep 1
            Enable-PnpDevice -InstanceId $d.InstanceId -Confirm:$false
        }
    }
    Start-Sleep 4
    & $list | ForEach-Object { [pscustomobject]@{ Id = $_.InstanceId; Status = "$($_.Status)" } }
}

$report = @()
$ok = $true
try {
    Copy-Item -ToSession $session -Path $exe -Destination 'C:\vcable\echoline_test.exe' -Force
    Write-Host "Setting up $Count cables..." -ForegroundColor Cyan
    $devs = Invoke-Command -Session $session -ScriptBlock $setCables -ArgumentList $Count, $true, $Formats
    $devs | ForEach-Object { Write-Host "  $($_.Id)  $($_.Status)" }
    if (@($devs | Where-Object Status -ne 'OK').Count) { throw "Not every cable started (see above)" }
    $report += Invoke-Command -Session $session { C:\vcable\echoline_test.exe --list 2>&1 | Out-String }

    Write-Host "Running $Count loopback tests, started 3 s apart ($Seconds s each)..." -ForegroundColor Cyan
    $results = Invoke-Command -Session $session -ArgumentList ((@($devs.Id)) -join ';'), $Seconds -ScriptBlock {
        param($idList, $sec)
        $ids = $idList -split ';'
        $procs = @()
        $i = 0
        foreach ($id in $ids) {
            $i++
            $out = "C:\vcable\multi$i.txt"
            $procs += [pscustomobject]@{ Id = $id; Out = $out
                P = Start-Process C:\vcable\echoline_test.exe -ArgumentList '--seconds', "$sec", '--exclusive', '--sync-format', '--device', $id -PassThru -RedirectStandardOutput $out -WindowStyle Hidden }
            Start-Sleep 3
        }
        foreach ($p in $procs) { $p.P.WaitForExit() }
        foreach ($p in $procs) { [pscustomobject]@{ Id = $p.Id; Rc = $p.P.ExitCode; Text = (Get-Content $p.Out -Raw) } }
    }
    foreach ($r in $results) {
        $line = ($r.Text -split "`n" | Where-Object { $_ -match 'RESULT' }) -join ''
        $pass = $r.Text -match 'RESULT: PASS'
        if (-not $pass) { $ok = $false }
        Write-Host ("  {0,-16} {1}" -f $r.Id, $line.Trim()) -ForegroundColor $(if ($pass) { 'Green' } else { 'Red' })
        $report += "==== $($r.Id) (rc=$($r.Rc))`n$($r.Text)"
    }
}
finally {
    if (-not $KeepCables) {
        Write-Host "Back to one cable..." -ForegroundColor Cyan
        try { Invoke-Command -Session $session -ScriptBlock $setCables -ArgumentList 1, $false, @() | Out-Null; Invoke-Command -Session $session { & C:\vcable\echoline_test.exe --seconds 3 --exclusive --sync-format 2>&1 | Out-Null }   <# also Windows' cached device format, back to 48000/16/2 #> } catch { Write-Host "  cleanup failed: $($_.Exception.Message)" -ForegroundColor Red }
    }
    Remove-PSSession $session -ErrorAction SilentlyContinue
}
$report -join "`n" | Set-Content (Join-Path $root 'out\vm\last-multicable-report.txt')
if ($ok) { Write-Host "`nMULTI-CABLE RESULT: PASS ($Count cables at once, bit-exact, no cross-talk)" -ForegroundColor Green }
else { Write-Host "`nMULTI-CABLE RESULT: FAIL - see out\vm\last-multicable-report.txt" -ForegroundColor Red; exit 1 }
