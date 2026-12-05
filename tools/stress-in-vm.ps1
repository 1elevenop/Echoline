# HOST script (elevated PowerShell on YOUR PC). Runs the M1 stress tests
# (docs\VM-TEST-M1.md Part 6, optionally Part 7) INSIDE the test VM and prints one
# PASS/FAIL table here. Nothing is installed or changed on this PC.
#
#   .\tools\stress-in-vm.ps1              # Part 6 stress tests (about 6 minutes)
#   .\tools\stress-in-vm.ps1 -Verifier    # same, with Driver Verifier on (Part 7, adds 2 reboots)
#
# Every audio check uses the exclusive-mode loopback tester, which must report
# bit-exact audio, no dropouts and silence when idle and after stop.
# Report:   out\vm\last-stress-report.txt   Full log: out\vm\stress-log.txt
#Requires -RunAsAdministrator
param(
    [string]$VMName = 'VCable-Test',
    [int]$Cycles = 10,
    [switch]$Verifier
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V

$outDir = Join-Path $root 'out\vm'
New-Item -ItemType Directory -Force $outDir | Out-Null
$logFile = Join-Path $outDir 'stress-log.txt'
$reportFile = Join-Path $outDir 'last-stress-report.txt'
Set-Content $logFile "Stress run $(Get-Date -Format s)  VM=$VMName  Cycles=$Cycles  Verifier=$Verifier"
function Log([string]$text) { Add-Content $logFile $text }
function Say([string]$text, [string]$color = 'Gray') { Write-Host $text -ForegroundColor $color; Log $text }

& (Join-Path $PSScriptRoot 'build-tester.ps1')
$exe = Join-Path $root 'out\tools\vcable_test.exe'

$login = Get-Content (Join-Path $outDir "$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))

# ---------------------------------------------------------------- session helpers
$script:session = $null
function Close-Session { if ($script:session) { Remove-PSSession $script:session -ErrorAction SilentlyContinue; $script:session = $null } }
function Open-Session {
    Close-Session
    if ((Get-VM -Name $VMName).State -ne 'Running') { Say "  starting the VM..."; Start-VM -Name $VMName }
    $deadline = (Get-Date).AddMinutes(10)
    while (-not $script:session) {
        try { $script:session = New-PSSession -VMName $VMName -Credential $cred -ErrorAction Stop }
        catch {
            if ((Get-Date) -gt $deadline) { throw "Could not connect to '$VMName': $($_.Exception.Message)" }
            Start-Sleep -Seconds 5
        }
    }
}
function VM([scriptblock]$sb, [object[]]$argList = @()) { Invoke-Command -Session $script:session -ScriptBlock $sb -ArgumentList $argList }

# State of the cable device inside the VM: 'absent', or 'OK/0', 'Error/10', ...
$devStateSb = {
    $d = Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'ROOT\VirtualAudioCable' }
    if (-not $d) { return 'absent' }
    $d = @($d)[0]
    $code = (Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_ProblemCode' -ErrorAction SilentlyContinue).Data
    "$($d.Status)/$code"
}
# Cable endpoints that are present inside the VM. Endpoint names end in "(<cable name>)",
# and the cable name is the device's friendly name (set by the driver from CableName).
$endpointsSb = {
    $d = @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'ROOT\VirtualAudioCable' })
    if (-not $d) { return 0 }
    $suffix = "($($d[0].FriendlyName))"
    @(Get-PnpDevice -Class AudioEndpoint -PresentOnly -ErrorAction SilentlyContinue |
        Where-Object { $_.FriendlyName.EndsWith($suffix) }).Count
}
function DevState { VM $devStateSb }

# Waits until the cable is OK/0 and both endpoints are present (endpoints appear a few
# seconds after the device starts).
function Wait-CableReady([int]$timeoutSec = 60) {
    $deadline = (Get-Date).AddSeconds($timeoutSec)
    do {
        $st = DevState; $eps = VM $endpointsSb
        if ($st -eq 'OK/0' -and $eps -ge 2) { Start-Sleep -Seconds 3; return $true }
        Start-Sleep -Seconds 2
    } while ((Get-Date) -lt $deadline)
    return $false
}

# One exclusive-mode loopback run. Returns $true on PASS; the full report goes to the log.
# If a run fails ONLY because the tester itself stalled (it reports 'render starvation' and
# the driver refused/detached nothing), it is retried once: that is the test app being too
# slow (common with Driver Verifier on), not a driver fault. Retries are counted for the report.
$script:stallRetries = 0
function Test-Loopback([int]$seconds, [string]$label, [switch]$IsRetry) {
    $r = VM {
        param($s)
        $t = & C:\vcable\vcable_test.exe --seconds $s --exclusive 2>&1 | Out-String
        [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t }
    } @($seconds)
    Log "---- loopback: $label (exit $($r.Rc))"
    Log $r.Text
    $script:lastLoopback = $r.Text
    if ($r.Rc -eq 0) { return $true }
    $stalled  = $r.Text -match 'render starvation\s*:\s*[1-9]'
    $driverOk = ($r.Text -match 'refused \(busy\)\s*:\s*0\b') -and ($r.Text -match 'streams detached\s*:\s*0\b')
    if ($stalled -and $driverOk -and -not $IsRetry) {
        $script:stallRetries++
        Say "    $label`: test app stalled (render starvation), driver clean - retrying once" Yellow
        return (Test-Loopback $seconds "$label (retry after app stall)" -IsRetry)
    }
    return $false
}
# The 'RESULT:' line plus any failing counter, for the table.
function LoopbackSummary {
    $lines = ($script:lastLoopback -split "`r?`n") | Where-Object { $_ -match 'FAIL|RESULT|ERROR|mismatch|first non-zero' }
    ($lines | Select-Object -First 3) -join ' | '
}

# Starts a 30 s exclusive stream in the VM, runs $action 5 s in (mid-playback), then waits
# for the stream to end. Returns what happened. Everything runs in one remote call so the
# background tester is a child of this call and cannot outlive it.
function Invoke-WhileStreaming([scriptblock]$action) {
    VM {
        param($actionText)
        $out = 'C:\vcable\bg-stream.txt'
        Remove-Item $out -ErrorAction SilentlyContinue
        $p = Start-Process C:\vcable\vcable_test.exe -ArgumentList '--seconds', '30', '--exclusive' `
                 -PassThru -RedirectStandardOutput $out
        Start-Sleep -Seconds 5
        $actionOut = & ([scriptblock]::Create($actionText)) 2>&1 | Out-String
        $exited = $p.WaitForExit(90000)
        if (-not $exited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
        [pscustomobject]@{
            ActionOutput = $actionOut
            StreamExited = $exited
            StreamExit   = $(if ($exited) { $p.ExitCode } else { $null })
            StreamText   = (Get-Content $out -Raw -ErrorAction SilentlyContinue)
        }
    } @($action.ToString())
}

# Restarts Windows in the VM and waits until it is back (new boot time).
function Restart-Guest {
    $before = VM { (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
    VM { shutdown.exe /r /t 3 /f | Out-Null }
    Close-Session
    Start-Sleep -Seconds 20
    $deadline = (Get-Date).AddMinutes(10)
    while ($true) {
        Open-Session
        $now = VM { (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
        if ($now -ne $before) { break }
        if ((Get-Date) -gt $deadline) { throw "The VM did not restart." }
        Close-Session; Start-Sleep -Seconds 5
    }
}

# ---------------------------------------------------------------- results
$results = New-Object System.Collections.Generic.List[object]
function Add-Result([string]$id, [string]$name, [string]$result, [string]$detail) {
    $results.Add([pscustomobject]@{ Test = $id; Check = $name; Result = $result; Detail = $detail })
    $color = switch ($result) { 'PASS' { 'Green' } 'FAIL' { 'Red' } default { 'Yellow' } }
    Say ("  {0,-5} {1}  {2}" -f $result, $name, $detail) $color
}
# Runs one test row; a dropped VM connection (blue screen, hang) is a FAIL, not an abort.
function Row([string]$id, [string]$name, [scriptblock]$body) {
    Say "`n[$id] $name" Cyan
    try { & $body }
    catch {
        Add-Result $id $name 'FAIL' "error: $($_.Exception.Message)"
        Log ($_ | Out-String)
        try { Open-Session } catch { Say "  could not reconnect to the VM: $($_.Exception.Message)" Red }
    }
}

# ================================================================ run
Say "Connecting to '$VMName'..." Cyan
Open-Session
VM { New-Item -ItemType Directory -Force C:\vcable | Out-Null; Get-Process vcable_test -ErrorAction SilentlyContinue | Stop-Process -Force }
$missing = VM { @('C:\vcable\install.ps1', 'C:\vcable\uninstall.ps1', 'C:\vcable\package\SimpleAudioSample.inf') |
                Where-Object { -not (Test-Path $_) } }
if ($missing) { Close-Session; throw "The driver bundle is missing in the VM ($($missing -join ', ')). Run .\tools\install-in-vm.ps1 first." }
Copy-Item -ToSession $script:session -Path $exe -Destination 'C:\vcable\vcable_test.exe' -Force
$vmStart = VM { Get-Date }
$verifierOn = $false

try {
    if ($Verifier) {
        Row '7.0' 'Driver Verifier on + reboot' {
            # Recovery point: if Verifier makes the VM blue-screen on every boot, restore this.
            Say "  checkpoint 'pre-stress-verifier' (recovery point)..."
            Checkpoint-VM -Name $VMName -SnapshotName 'pre-stress-verifier'
            Open-Session      # the checkpoint breaks the PowerShell Direct session; reconnect
            $o = VM { verifier.exe /standard /driver SimpleAudioSample.sys 2>&1 | Out-String }
            Log $o
            $script:verifierOn = $true      # set before the reboot, so 'finally' always resets it
            Restart-Guest
            $q = VM { verifier.exe /querysettings 2>&1 | Out-String }
            Log $q
            if ($q -match '(?i)simpleaudiosample\.sys') { Add-Result '7.0' 'Driver Verifier on + reboot' 'PASS' 'Verifier active for SimpleAudioSample.sys' }
            else { Add-Result '7.0' 'Driver Verifier on + reboot' 'FAIL' 'Verifier not active after reboot (see log)' }
        }
    }

    Row '0' 'Baseline: cable ready + 10 s loopback' {
        $ok = Wait-CableReady
        if (-not $ok) { Add-Result '0' 'Baseline' 'FAIL' "cable not ready: $(DevState), endpoints $(VM $endpointsSb). Run .\tools\install-in-vm.ps1 -Reinstall"; return }
        if (Test-Loopback 10 'baseline') { Add-Result '0' 'Baseline loopback' 'PASS' '10 s bit-exact' }
        else { Add-Result '0' 'Baseline loopback' 'FAIL' (LoopbackSummary) }
    }

    Row '6.1/6.2' "Start/stop playback and recording $Cycles times" {
        $passed = 0; $firstFail = ''
        for ($i = 1; $i -le $Cycles; $i++) {
            if (Test-Loopback 3 "cycle $i") { $passed++ }
            elseif (-not $firstFail) { $firstFail = "cycle ${i}: $(LoopbackSummary)" }
            Write-Host "    cycle $i/$Cycles done"
        }
        $res = if ($passed -eq $Cycles) { 'PASS' } else { 'FAIL' }
        Add-Result '6.1/6.2' 'Start/stop cycles' $res "$passed/$Cycles clean (each: idle silence, bit-exact, silence after stop) $firstFail"
    }

    Row '6.3' 'Switch default device while playing' {
        # Needs a second playback device. In this VM that is 'Remote Audio', which exists only
        # while someone is connected through VMConnect in an enhanced session.
        $r = VM { $t = & C:\vcable\vcable_test.exe --switch-default 5 --exclusive 2>&1 | Out-String; [pscustomobject]@{ Text = $t; Rc = $LASTEXITCODE } }
        Log "---- 6.3 output (rc=$($r.Rc)):`n$($r.Text)"
        switch ($r.Rc) {
            0 { Add-Result '6.3' 'Switch default device' 'PASS' '5 switches cable <-> other device while playing; loopback bit-exact after' }
            3 { Add-Result '6.3' 'Switch default device' 'SKIP' 'no second playback device; connect to the VM in an enhanced session and rerun (or run C:\vcable\vcable_test.exe --switch-default 5 --exclusive in the VM window)' }
            default { Add-Result '6.3' 'Switch default device' 'FAIL' "exit $($r.Rc), see log" }
        }
    }

    Row '6.4' 'Disable / enable the cable while streaming' {
        $r = Invoke-WhileStreaming {
            $d = Get-PnpDevice -PresentOnly | Where-Object { $_.HardwareID -contains 'ROOT\VirtualAudioCable' }
            Disable-PnpDevice -InstanceId $d.InstanceId -Confirm:$false
            Start-Sleep -Seconds 3
            Enable-PnpDevice -InstanceId $d.InstanceId -Confirm:$false
        }
        Log "---- 6.4 action output:`n$($r.ActionOutput)`n---- background stream (exited=$($r.StreamExited), code=$($r.StreamExit)):`n$($r.StreamText)"
        $ready = Wait-CableReady
        $audio = $ready -and (Test-Loopback 10 'after disable/enable')
        $notes = @()
        if (-not $r.StreamExited) { $notes += 'the running stream hung after disable (killed)' }
        if (-not $ready) { $notes += "cable not back: $(DevState)" }
        elseif (-not $audio) { $notes += "audio after enable: $(LoopbackSummary)" }
        if ($ready -and $audio -and $r.StreamExited) { Add-Result '6.4' 'Disable/enable while streaming' 'PASS' 'device came back, audio bit-exact again' }
        else { Add-Result '6.4' 'Disable/enable while streaming' 'FAIL' ($notes -join '; ') }
    }

    Row '6.5' 'Save / restore the VM, then play' {
        Close-Session
        Say "  saving the VM..."
        Save-VM -Name $VMName
        Start-Sleep -Seconds 3
        Say "  restoring the VM..."
        Start-VM -Name $VMName
        Open-Session
        $ready = Wait-CableReady
        if ($ready -and (Test-Loopback 10 'after save/restore')) { Add-Result '6.5' 'Save/restore' 'PASS' 'audio bit-exact after restore' }
        elseif (-not $ready) { Add-Result '6.5' 'Save/restore' 'FAIL' "cable not ready after restore: $(DevState)" }
        else { Add-Result '6.5' 'Save/restore' 'FAIL' (LoopbackSummary) }
    }

    Row '6.6' 'Uninstall while audio is playing' {
        # The VM's execution policy blocks .ps1 files; bypass it for this one process only.
        $r = Invoke-WhileStreaming { powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\vcable\uninstall.ps1 }
        Log "---- 6.6 uninstall output:`n$($r.ActionOutput)`n---- background stream (exited=$($r.StreamExited), code=$($r.StreamExit)):`n$($r.StreamText)"
        Start-Sleep -Seconds 3
        $st = DevState; $eps = VM $endpointsSb
        $notes = @()
        if ($st -ne 'absent') { $notes += "device still present ($st)" }
        if ($eps -gt 0) { $notes += "$eps cable endpoint(s) still present" }
        if (-not $r.StreamExited) { $notes += 'the running stream hung after uninstall (killed)' }
        # devcon's own wording when Windows could not release the device because a stream still
        # had it open (uninstall.ps1's closing line also mentions "reboot", so match devcon's text
        # only). That is normal Windows behavior for an in-use device, not a driver fault: reboot,
        # then the device must be gone. Rebooting here also keeps the old adapter from blocking
        # the reinstall in 6.7 (only one adapter instance is allowed).
        $needsReboot = $r.ActionOutput -match '(?i)removed on reboot|to complete, reboot'
        if ($needsReboot -and $r.StreamExited) {
            Say '  devcon asked for a reboot (device was in use); restarting the VM...'
            Restart-Guest
            $st = DevState; $eps = VM $endpointsSb
            $notes = @()
            if ($st -ne 'absent') { $notes += "device still present after reboot ($st)" }
            if ($eps -gt 0) { $notes += "$eps cable endpoint(s) still present after reboot" }
            if ($notes.Count -eq 0) { Add-Result '6.6' 'Uninstall while playing' 'PASS' 'no crash; device was in use, removed after one reboot (normal)' }
            else { Add-Result '6.6' 'Uninstall while playing' 'FAIL' ($notes -join '; ') }
        }
        elseif ($notes.Count -eq 0) { Add-Result '6.6' 'Uninstall while playing' 'PASS' 'device and endpoints removed, no reboot needed' }
        else {
            if ($needsReboot) { $notes += 'devcon says a reboot is needed' }
            Add-Result '6.6' 'Uninstall while playing' 'FAIL' ($notes -join '; ')
        }
    }

    Row '6.7' 'Reinstall, then play' {
        $o = VM { powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\vcable\install.ps1 2>&1 | Out-String }
        Log "---- 6.7 install output:`n$o"
        $ready = Wait-CableReady
        if ($ready -and (Test-Loopback 10 'after reinstall')) { Add-Result '6.7' 'Reinstall' 'PASS' 'audio bit-exact after reinstall' }
        elseif (-not $ready) { Add-Result '6.7' 'Reinstall' 'FAIL' "cable not ready after install: $(DevState) (see log). Fix with .\tools\install-in-vm.ps1 -Reinstall" }
        else { Add-Result '6.7' 'Reinstall' 'FAIL' (LoopbackSummary) }
    }

    Row 'crash' 'No blue screen / unexpected restart during the run' {
        $c = VM {
            param($since)
            $ev = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; StartTime = $since } -ErrorAction SilentlyContinue |
                    Where-Object { ($_.Id -eq 1001 -and $_.ProviderName -match 'WER-SystemErrorReporting') -or
                                   ($_.Id -eq 41 -and $_.ProviderName -match 'Kernel-Power') })
            $dumps = @(Get-ChildItem C:\Windows\Minidump -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -gt $since })
            # Counts are returned explicitly: an empty list does not survive remoting as "nothing".
            [pscustomobject]@{
                Count  = $ev.Count + $dumps.Count
                Events = [string[]]@($ev | ForEach-Object { "$($_.TimeCreated) [$($_.Id)] $($_.Message -replace '\s+', ' ')" })
                Dumps  = [string[]]@($dumps | ForEach-Object { $_.FullName })
            }
        } @($vmStart)
        if ([int]$c.Count -eq 0) { Add-Result 'crash' 'No crash' 'PASS' 'no bugcheck or unexpected restart logged' }
        else {
            Log "---- crash evidence:`n$($c.Events -join "`n")`n$($c.Dumps -join "`n")"
            Add-Result 'crash' 'No crash' 'FAIL' "blue screen/unexpected restart: $(@($c.Events)[0]) $($c.Dumps -join ', ')"
        }
    }
}
finally {
    if ($verifierOn) {
        Say "`n[7.9] Turning Driver Verifier off + reboot" Cyan
        try {
            Open-Session
            Log (VM { verifier.exe /reset 2>&1 | Out-String })
            Restart-Guest
            Say "  Verifier is off again."
        }
        catch {
            Say "  could not turn Verifier off: $($_.Exception.Message)" Red
            Say "  If the VM keeps crashing on boot, restore the recovery point (host, Administrator):" Red
            Say "    Stop-VM -Name $VMName -TurnOff -Force; Restore-VMCheckpoint -VMName $VMName -Name pre-stress-verifier -Confirm:`$false" Red
            Say "  Otherwise, in the VM run:  verifier /reset   then restart it." Red
        }
    }
    Close-Session
}

# ---------------------------------------------------------------- report
$table = $results | Format-Table Test, Result, Check, Detail -AutoSize -Wrap | Out-String -Width 220
$failed = @($results | Where-Object { $_.Result -eq 'FAIL' }).Count
$passedCount = @($results | Where-Object { $_.Result -eq 'PASS' }).Count
if ($failed -eq 0) { $verdict = "STRESS RESULT: PASS ($passedCount checks passed)" }
else { $verdict = "STRESS RESULT: FAIL ($failed check(s) failed) - paste this table to Claude; details in out\vm\stress-log.txt" }
if ($script:stallRetries) { $verdict += "`nNote: $($script:stallRetries) loopback run(s) were retried once after the test app stalled (driver was clean). See stress-log.txt." }
$report = "Virtual Cable stress test  $(Get-Date -Format s)  Verifier=$Verifier`n$table`n$verdict"
Set-Content $reportFile $report
Log $report
Write-Host "`n=========== Virtual Cable stress test ===========" -ForegroundColor Cyan
Write-Host $table
Write-Host $verdict -ForegroundColor $(if ($failed -eq 0) { 'Green' } else { 'Red' })
