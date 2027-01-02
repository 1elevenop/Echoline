# VM ONLY, in the signed-in desktop (engine-in-vm.ps1 starts it with run-interactive.ps1).
# Sends a real sound through the mixer engine and two cables:
#
#   echoline_test --> cable "Eng A" --> engine input 6 --> bus --> cable "Eng B" --> engine input 7
#
# and checks that it arrives in every run: internal clock, a cable as the clock (A1), exclusive mode,
# and a 10 ms buffer.
param([int]$Seconds = 15, [string]$Dir = 'C:\vcable', [switch]$Endurance)
$ErrorActionPreference = 'Stop'
$name = 'vmtest'
$fails = 0
function Check([string]$what, [bool]$ok, [string]$detail) {
    $script:fails += [int](-not $ok)
    "  {0}  {1}  {2}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $what, $detail
}
$data = Join-Path $env:TEMP "echoline-engine-$name"
Remove-Item $data -Recurse -Force -ErrorAction SilentlyContinue
$engine = Start-Process "$Dir\echoline-engine.exe" -ArgumentList '--name', $name, '--data', "`"$data`"" -PassThru -WindowStyle Hidden
$player = $null
$pipe = $null
try {
    $session = (Get-Process -Id $PID).SessionId
    for ($i = 0; $i -lt 40 -and -not $pipe; $i++) {
        $p = New-Object System.IO.Pipes.NamedPipeClientStream('.', "EcholineEngine-$session-$name", [System.IO.Pipes.PipeDirection]::InOut)
        try { $p.Connect(500); $pipe = $p } catch { $p.Dispose(); Start-Sleep -Milliseconds 250 }
    }
    if (-not $pipe) { throw "the engine does not answer (ended: $($engine.HasExited))" }
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    $reader = New-Object System.IO.StreamReader($pipe, $utf8)
    $writer = New-Object System.IO.StreamWriter($pipe, $utf8)
    $writer.AutoFlush = $true
    function Ask($request) {
        $writer.Write((ConvertTo-Json $request -Compress) + "`n")
        $a = $reader.ReadLine() | ConvertFrom-Json
        if (-not $a.ok) { throw "$($request.verb): $($a.error)" }
        $a
    }
    $devices = (Ask @{ verb = 'devices' }).devices
    function Id([string]$n) {
        $d = $devices | Where-Object name -eq $n
        if (-not $d) { throw "Windows does not show '$n'. It shows: $(($devices | ForEach-Object name) -join ', ')" }
        @($d)[0].id
    }
    $aOut = Id 'Output (Eng A)'; $bIn = Id 'Input (Eng B)'; $bOut = Id 'Output (Eng B)'

    # The levels page: strip input 6 (index 5) starts at byte 32 + 5 * 32.
    $file = [System.IO.MemoryMappedFiles.MemoryMappedFile]::OpenExisting("Local\EcholineEngineLevels-$name", [System.IO.MemoryMappedFiles.MemoryMappedFileRights]::Read)
    $view = $file.CreateViewAccessor(0, 840, [System.IO.MemoryMappedFiles.MemoryMappedFileAccess]::Read)
    function Level([int]$at) { $view.ReadSingle($at) }

    # Input 7 only listens: it plays on no bus, so the sound cannot run in a circle.
    foreach ($b in 'A1', 'A2', 'A3', 'A4', 'A5', 'B1', 'B2', 'B3') { $null = Ask @{ verb = 'set'; name = "Strip[6].$b"; value = 0 } }
    $null = Ask @{ verb = 'set'; name = 'Strip[5].B1'; value = 1 }

    $runs = @(
            @{ Name = 'internal clock'; Bus = 'Bus[5]'; Exclusive = $false; Clock = 'internal' },
            @{ Name = 'cable as clock (A1)'; Bus = 'Bus[0]'; Exclusive = $false; Clock = 'device' },
            @{ Name = 'exclusive mode'; Bus = 'Bus[0]'; Exclusive = $true; Clock = 'device' },
            @{ Name = 'exclusive mode, 10 ms buffer'; Bus = 'Bus[0]'; Exclusive = $true; Clock = 'device'; Period = 10 })
    if ($Endurance) {
        # The player caps a recording at 1200 seconds. Measure four full 15-minute windows.
        # The cable's minimum period (ECHOLINE_MIN_PACKET_PERIOD_HNS) is 3 ms = 144 frames at 48 kHz.
        $Seconds = 900
        $runs = foreach ($part in 1..4) {
            @{ Name = "3 ms (144 frames) under load, $part/4"; Bus = 'Bus[0]'; Exclusive = $true
               Clock = 'device'; Period = 3 }
        }
    }
    foreach ($run in $runs) {
        "`n$($run.Name):"
        foreach ($s in 'Strip[5]', 'Strip[6]', 'Bus[0]', 'Bus[5]') { $null = Ask @{ verb = 'open'; slot = $s; id = $null } }
        Start-Sleep 1
        $silent = Level (32 + 6 * 32)
        if ($Endurance) {
            # One normal-priority CPU worker in the guest. Bound its lifetime even if the test exits.
            $work = '$timer = [Diagnostics.Stopwatch]::StartNew(); while ($timer.Elapsed.TotalSeconds -lt 930) { [Threading.Thread]::SpinWait(100000) }'
            $load = Start-Process powershell.exe -ArgumentList '-NoProfile', '-Command', $work -PassThru -WindowStyle Hidden
        }
        $player = Start-Process "$Dir\echoline_test.exe" -ArgumentList '--seconds', ([math]::Min(1200, $Seconds + 30)), '--device', $env:ENG_A_ID -PassThru -WindowStyle Hidden `
            -RedirectStandardOutput "$Dir\engine-player.txt"
        $null = Ask @{ verb = 'open'; slot = $run.Bus; id = $bIn; exclusive = $run.Exclusive; periodMs = $run.Period }
        $null = Ask @{ verb = 'open'; slot = 'Strip[5]'; id = $aOut; exclusive = $false }
        $null = Ask @{ verb = 'open'; slot = 'Strip[6]'; id = $bOut; exclusive = $false }
        Start-Sleep 4
        $before = Ask @{ verb = 'status' }
        if ($Endurance) {
            if ($before.clock -ne 'device' -or $before.rate -ne 48000 -or $before.block -ne 144) {
                throw "A1 must run at 144 frames (3 ms cable minimum), 48000 Hz. Got $($before.clock), $($before.block) frames, $($before.rate) Hz."
            }
            $cpuStart = $load.TotalProcessorTime.TotalSeconds
        }
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $first = 0.0; $last = 0.0; $gaps = 0; $reads = 0
        while ($clock.Elapsed.TotalSeconds -lt $Seconds) {
            $a = Level (32 + 5 * 32); $b = Level (32 + 6 * 32)
            $first = [math]::Max($first, $a); $last = [math]::Max($last, $b)
            $reads++; if ($a -gt 0.01 -and $b -lt 0.001) { $gaps++ }
            Start-Sleep -Milliseconds 50
        }
        $after = Ask @{ verb = 'status' }
        Check 'the test sound plays' (-not $player.HasExited) $(if ($player.HasExited) { "echoline_test ended, see $Dir\engine-player.txt" })
        if ($Endurance) {
            if ($load.HasExited) { throw 'The CPU worker exited early.' }
            $load.Refresh()
            $cpuSeconds = $load.TotalProcessorTime.TotalSeconds - $cpuStart
            $load.Kill()
            Check 'CPU worker ran' ($cpuSeconds -gt 0) ("{0:0.0} CPU seconds in {1} s" -f $cpuSeconds, $Seconds)
            Check 'buffer size' ($after.block -eq 144 -and $after.rate -eq 48000) "$($after.block) frames at $($after.rate) Hz"
            Check 'no silent output while input plays' ($gaps -eq 0) "$gaps of $reads checks"
        } elseif ($run.Period) {
            $ms = 1000 * $after.block / $after.rate
            Check 'buffer size' ([math]::Abs($ms - $run.Period) -lt 1) ("{0:0.0} ms, wanted {1}" -f $ms, $run.Period)
        }
        $rate = ($after.frames - $before.frames) / $clock.Elapsed.TotalSeconds
        foreach ($slot in 'Strip[5]', 'Strip[6]', $run.Bus) {
            $d = $after.devices | Where-Object slot -eq $slot
            $old = $before.devices | Where-Object slot -eq $slot
            if (-not $d -or -not $old) { throw "Missing device status for $slot" }
            Check "$($d.slot) runs" ($d.state -eq 'running') "$($d.state), $($d.rate) Hz, $($d.latencyMs) ms"
            Check "$($d.slot) has no dropouts" ($d.dropouts -eq $old.dropouts) "$($d.dropouts - $old.dropouts) in $Seconds s"
        }
        Check 'clock' ($after.clock -eq $run.Clock) "$($after.clock), block of $($after.block) frames"
        Check 'speed' ([math]::Abs($rate / $after.rate - 1) -lt 0.02) ("{0:0} frames per second, wanted {1}" -f $rate, $after.rate)
        Check 'sound comes in' ($first -gt 0.01) ("peak {0:0.000}" -f $first)
        Check 'sound arrives behind both cables' ($last -gt 0.01) ("peak {0:0.000}, before the start {1:0.000}, silent in $gaps of $reads looks" -f $last, $silent)
        if (-not $player.HasExited) { $player.Kill() }
    }
    $view.Dispose(); $file.Dispose()
    $null = Ask @{ verb = 'stop' }
    Check 'the engine ends' ($engine.WaitForExit(10000)) ''
}
catch { "  FAIL  $($_.Exception.Message)"; $fails++ }
finally {
    if ($load -and -not $load.HasExited) { $load.Kill() }
    if ($pipe) { $pipe.Dispose() }
    if ($player -and -not $player.HasExited) { $player.Kill() }
    if (-not $engine.HasExited) { $engine.Kill() }
    Remove-Item $data -Recurse -Force -ErrorAction SilentlyContinue
}
"`nRESULT: $(if ($fails) { "FAIL ($fails)" } else { 'PASS' })"
exit [int]($fails -gt 0)
