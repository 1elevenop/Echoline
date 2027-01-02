# Measures how fast and light the Echoline app is: start time, CPU, memory, file size.
# Runs on any Windows PC, no admin. Installs nothing. Windows PowerShell 5.1 or PowerShell 7.
#
#   .\tools\perf-baseline.ps1 -Preview                          # the new build, made-up cables
#   .\tools\perf-baseline.ps1 -Exe old.exe,new.exe -Preview     # two builds in turns, change in percent
#   .\tools\perf-baseline.ps1 -Compare out\perf\old.json        # against an earlier run on the same PC
#
# -Preview starts the app with 4 made-up cables. It skips the cable list and the app scan, so
# measure those with real cables: tools\perf-in-vm.ps1.
#
# Start time: from process start until the window is visible and answers a message. The first
# launch also unpacks the app's files; it is measured with a new, empty unpack folder.
# CPU: percent of ONE core. Every launch ends before 30 s, when the app's update check starts.
# Every state is measured in two rounds, the second in reverse order (old, new, new, old), so that
# a build gains nothing from its place in the row. "late" is the second half of each measurement:
# work that ends soon after the start (.NET compiles busy code again) is gone by then.
# To see how large the noise is, give the same build twice: -Exe old.exe,old.exe,new.exe
# Report: a table, and out\perf\<time>.json (no user or computer name in it).
param(
    [string[]]$Exe,
    [switch]$Preview,
    [ValidateRange(1, 50)][int]$Runs = 5,
    [ValidateRange(2, 20)][int]$Seconds = 15,
    [ValidateSet('Open', 'Minimized', 'Tray')][string[]]$States = @('Open', 'Minimized', 'Tray'),
    [string]$OutFile,
    [string]$Compare
)
$ErrorActionPreference = 'Stop'
if (-not $Exe) { $Exe = @(Join-Path (Split-Path $PSScriptRoot -Parent) 'out\tools\EcholineManager.exe') }
$Exe = @($Exe | ForEach-Object { if (-not (Test-Path $_)) { throw "Not found: $_ (build it with tools\build-manager.ps1)." }; (Resolve-Path $_).ProviderPath })
if (Get-Process EcholineManager -ErrorAction SilentlyContinue) {
    throw 'Echoline is already running and only one copy can run. Close it first (tray icon > Exit).'
}
Add-Type -Namespace EcholinePerf -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr h, uint msg, IntPtr w, IntPtr l, uint flags, uint ms, out IntPtr result);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
'@
$W = [EcholinePerf.Win]

# Starts the app and waits for its window. Returns the process, the window and the start time in ms.
function Launch([string]$path, [string]$extractDir) {
    $si = New-Object System.Diagnostics.ProcessStartInfo $path
    $si.UseShellExecute = $false
    if ($Preview) { $si.Arguments = '--preview' }
    if ($extractDir) { $si.EnvironmentVariables['DOTNET_BUNDLE_EXTRACT_BASE_DIR'] = $extractDir }
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $p = [System.Diagnostics.Process]::Start($si)
    while ($clock.Elapsed.TotalSeconds -lt 60) {
        $p.Refresh()
        if ($p.HasExited) { throw "$path closed itself (exit code $($p.ExitCode))." }
        $h = $p.MainWindowHandle
        if ($h -ne [IntPtr]::Zero -and $W::IsWindowVisible($h)) {
            $r = [IntPtr]::Zero
            if ($W::SendMessageTimeout($h, 0, [IntPtr]::Zero, [IntPtr]::Zero, 2, 10000, [ref]$r) -ne [IntPtr]::Zero) {
                return [pscustomobject]@{ Process = $p; Window = $h; Ms = [math]::Round($clock.Elapsed.TotalMilliseconds) }
            }
        }
        Start-Sleep -Milliseconds 2
    }
    Stop-App $p
    throw "$path showed no window in 60 s. Is somebody signed in to this desktop?"
}
function Stop-App($p) {
    if (-not $p.HasExited) { try { $p.Kill() } catch { if (-not $p.HasExited) { throw } } }
    $p.WaitForExit(10000) | Out-Null
}

# CPU and memory in one window state. $null when the app cannot reach that state.
function MeasureState([string]$path, [string]$state) {
    $a = Launch $path
    try {
        if ($state -eq 'minimized') { $W::ShowWindow($a.Window, 6) | Out-Null }
        if ($state -eq 'tray') { $W::PostMessage($a.Window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }   # WM_CLOSE hides it
        Start-Sleep 5
        if ($a.Process.HasExited) { Write-Host "  tray: skipped, 'close to tray' is off in the app's settings"; return $null }
        $ok = switch ($state) {
            'open' { $W::IsWindowVisible($a.Window) -and -not $W::IsIconic($a.Window) }
            'minimized' { $W::IsIconic($a.Window) }
            'tray' { -not $W::IsWindowVisible($a.Window) }
        }
        if (-not $ok) { throw "The window did not go to the state '$state'." }
        $a.Process.Refresh()
        $cpu = $a.Process.TotalProcessorTime.TotalMilliseconds
        $clock = [System.Diagnostics.Stopwatch]::StartNew()
        Start-Sleep -Milliseconds ($Seconds * 500)
        $a.Process.Refresh()
        $midCpu = $a.Process.TotalProcessorTime.TotalMilliseconds
        $midTime = $clock.Elapsed.TotalMilliseconds
        Start-Sleep -Milliseconds ($Seconds * 500)
        $a.Process.Refresh()
        $endCpu = $a.Process.TotalProcessorTime.TotalMilliseconds
        $endTime = $clock.Elapsed.TotalMilliseconds
        [pscustomobject]@{
            CpuPercent = [math]::Round(100 * ($endCpu - $cpu) / $endTime, 2)
            CpuLatePercent = [math]::Round(100 * ($endCpu - $midCpu) / ($endTime - $midTime), 2)
            WorkingSetMB = [math]::Round($a.Process.WorkingSet64 / 1MB, 1)
            PrivateMB = [math]::Round($a.Process.PrivateMemorySize64 / 1MB, 1)
        }
    }
    finally { Stop-App $a.Process }
}
# The average of the rounds, plus the single CPU values.
function Combine($rounds) {
    $rounds = @($rounds | Where-Object { $_ })
    if (-not $rounds) { return $null }
    $avg = { param($name) [math]::Round(($rounds | Measure-Object $name -Average).Average, 2) }
    [pscustomobject]@{
        CpuPercent = & $avg CpuPercent; CpuRounds = @($rounds | ForEach-Object CpuPercent)
        CpuLatePercent = & $avg CpuLatePercent; CpuLateRounds = @($rounds | ForEach-Object CpuLatePercent)
        WorkingSetMB = & $avg WorkingSetMB; PrivateMB = & $avg PrivateMB
    }
}
function Median($v) { $s = @($v | Sort-Object); $n = $s.Count; if ($n % 2) { $s[($n - 1) / 2] } else { ($s[$n / 2 - 1] + $s[$n / 2]) / 2 } }

$results = @($Exe | ForEach-Object {
    [pscustomobject]@{
        Version = (Get-Item $_).VersionInfo.FileVersion
        SizeMB = [math]::Round((Get-Item $_).Length / 1MB, 1)
        FirstStartMs = $null; StartMs = @(); StartMedianMs = $null
        Open = $null; Minimized = $null; Tray = $null
    }
})
# With several builds, each round starts every build once, so a busy moment hits them alike.
for ($i = 0; $i -lt $Exe.Count; $i++) {
    $dir = Join-Path ([IO.Path]::GetTempPath()) ('echoline-perf-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $dir | Out-Null
    try { $a = Launch $Exe[$i] $dir; $results[$i].FirstStartMs = $a.Ms; Stop-App $a.Process }
    finally { Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue }
}
foreach ($path in $Exe) { Stop-App (Launch $path).Process }        # fills the unpack folder; not counted
for ($n = 1; $n -le $Runs; $n++) {
    for ($i = 0; $i -lt $Exe.Count; $i++) { $a = Launch $Exe[$i]; Stop-App $a.Process; $results[$i].StartMs += $a.Ms }
}
foreach ($state in $States) {
    $rounds = @($Exe | ForEach-Object { , (New-Object System.Collections.ArrayList) })
    $order = @(0..($Exe.Count - 1)) + @(($Exe.Count - 1)..0)
    foreach ($i in $order) { $rounds[$i].Add((MeasureState $Exe[$i] $state.ToLowerInvariant())) | Out-Null }
    for ($i = 0; $i -lt $Exe.Count; $i++) { $results[$i].$state = Combine $rounds[$i] }
}
foreach ($r in $results) { $r.StartMedianMs = Median $r.StartMs }

$os = [Environment]::OSVersion.Version.ToString()
$cpuName = (Get-ItemProperty 'HKLM:\HARDWARE\DESCRIPTION\System\CentralProcessor\0').ProcessorNameString.Trim()
$report = [pscustomobject]@{
    TimeUtc = [DateTime]::UtcNow.ToString('s'); Windows = $os; Cpu = $cpuName
    Mode = $(if ($Preview) { 'preview' } else { 'real cables' }); Seconds = $Seconds; Builds = $results
}
if (-not $OutFile) { $OutFile = Join-Path (Split-Path $PSScriptRoot -Parent) ("out\perf\{0:yyyyMMdd-HHmmss}.json" -f (Get-Date)) }
$folder = Split-Path $OutFile -Parent
if ($folder) { New-Item -ItemType Directory -Force $folder | Out-Null }
$report | ConvertTo-Json -Depth 5 | Set-Content $OutFile -Encoding UTF8

# Table: one column per build, plus the change from the first to the last one.
$columns = @($results)
if ($Compare) {
    $old = Get-Content $Compare -Raw | ConvertFrom-Json
    if ($old.Mode -ne $report.Mode) { throw "$Compare was measured with '$($old.Mode)', this run with '$($report.Mode)'." }
    if ($old.Cpu -ne $cpuName) { Write-Host "Warning: $Compare is from another CPU ($($old.Cpu))." -ForegroundColor Yellow }
    $columns = @(@($old.Builds)[-1]) + $columns
}
$rows = @(
    @('First start (ms)', { param($r) $r.FirstStartMs }), @('Start, median (ms)', { param($r) $r.StartMedianMs }),
    @('CPU open (% of a core)', { param($r) $r.Open.CpuPercent }, { param($r) $r.Open.CpuRounds }),
    @('CPU open, late', { param($r) $r.Open.CpuLatePercent }, { param($r) $r.Open.CpuLateRounds }),
    @('CPU minimized', { param($r) $r.Minimized.CpuPercent }, { param($r) $r.Minimized.CpuRounds }),
    @('CPU in tray', { param($r) $r.Tray.CpuPercent }, { param($r) $r.Tray.CpuRounds }),
    @('Memory open (MB)', { param($r) $r.Open.WorkingSetMB }), @('Private memory open (MB)', { param($r) $r.Open.PrivateMB }),
    @('Private memory in tray (MB)', { param($r) $r.Tray.PrivateMB }), @('File size (MB)', { param($r) $r.SizeMB })
)
Write-Host "`nEcholine app, $($report.Mode), $Runs starts, 2 x $Seconds s per state, Windows $os, $cpuName"
Write-Host ('{0,-30}' -f 'Version') -NoNewline
foreach ($c in $columns) { Write-Host ('{0,12}' -f $c.Version) -NoNewline }
Write-Host $(if ($columns.Count -gt 1) { '{0,12}' -f 'change' } else { '' })
foreach ($row in $rows) {
    $v = @($columns | ForEach-Object { & $row[1] $_ })
    $line = '{0,-30}' -f $row[0]
    foreach ($x in $v) { $line += '{0,12}' -f $(if ($null -eq $x) { '-' } else { $x }) }
    if ($v.Count -gt 1 -and $v[0] -and $null -ne $v[-1]) { $line += '{0,11:+0;-0;0}%' -f (100 * ($v[-1] - $v[0]) / $v[0]) }
    if ($row.Count -gt 2 -and @($v | Where-Object { $_ }).Count) {
        # Rounds of one build that differ more than the builds do: the change means nothing.
        $all = @($columns | ForEach-Object { , @(& $row[2] $_) })
        $spread = ($all | ForEach-Object { $m = $_ | Measure-Object -Minimum -Maximum; $m.Maximum - $m.Minimum } | Measure-Object -Maximum).Maximum
        $line += '   rounds ' + (($all | ForEach-Object { $_ -join '/' }) -join ', ')
        if ($v.Count -gt 1 -and [math]::Abs($v[-1] - $v[0]) -le $spread) { $line += '  (not clear)' }
    }
    Write-Host $line
}
Write-Host "`nSaved $OutFile"
