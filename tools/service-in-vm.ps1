# HOST script (elevated PowerShell on YOUR PC). M9 check of the Echoline service: registers
# "echoline.exe service" as a temporary LocalSystem service in the VM, talks to it over the
# \\.\pipe\Echoline pipe (version, list, add, set, rename, restart, disable/enable, remove, bad
# requests), checks its Event Log entries, then stops and deletes it. Starts and ends with one cable.
# Report: out\vm\last-service-report.txt
#Requires -RunAsAdministrator
param([string]$VMName = 'VCable-Test', [switch]$NoBuild)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
if (-not $NoBuild) { & (Join-Path $PSScriptRoot 'build-manager.ps1') -NoTest; & (Join-Path $PSScriptRoot 'build-tester.ps1') }

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))
$session = New-PSSession -VMName $VMName -Credential $cred
$log = New-Object System.Collections.Generic.List[string]
$fails = 0

function Check([string]$what, [bool]$ok, [string]$detail = '') {
    $script:fails += [int](-not $ok)
    Write-Host ("  {0}  {1}  {2}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $what, $detail) -ForegroundColor $(if ($ok) { 'Green' } else { 'Red' })
    $log.Add("[$(if ($ok) { 'PASS' } else { 'FAIL' })] $what $detail")
}
# One request line to the service pipe, as the VM's admin session; returns the parsed response.
function Pipe([string]$json) {
    $r = Invoke-Command -Session $session -ArgumentList $json {
        param($json)
        $p = New-Object System.IO.Pipes.NamedPipeClientStream('.', 'Echoline', 'InOut', 'None', 'Identification')   # as ServiceClient
        try {
            $p.Connect(5000)
            $w = New-Object System.IO.StreamWriter($p); $w.WriteLine($json); $w.Flush()
            (New-Object System.IO.StreamReader($p)).ReadLine()
        } finally { $p.Dispose() }
    }
    $log.Add("> $json`n< $r")
    $r | ConvertFrom-Json
}
# The echoline CLI in the VM (admin session); --via-service makes it use the service like a standard user.
function EchoCli([string[]]$a) {
    $r = Invoke-Command -Session $session -ArgumentList (,$a) { param($a) $t = (& C:\vcable\echoline.exe @a 2>&1 | ForEach-Object { "$_" }) -join "`n"; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } }
    $log.Add("> echoline $($a -join ' ')  (exit $($r.Rc))`n$($r.Text)")
    $r
}
function Endpoints { Invoke-Command -Session $session { @(Get-PnpDevice -Class AudioEndpoint -PresentOnly | Where-Object Status -eq 'OK' | ForEach-Object FriendlyName) } }
function WaitEndpoint([string]$want) { for ($i = 0; $i -lt 20; $i++) { if ((Endpoints) -contains $want) { return }; Start-Sleep 1 } }
function Loopback([string]$dev) {
    Invoke-Command -Session $session -ArgumentList $dev { param($d) $t = & C:\vcable\echoline_test.exe --seconds 3 --exclusive --device $d 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT|device format' }) -join ' | ' }
}

try {
    Invoke-Command -Session $session {
        # The service is EcholineSvc. Never touch "Echoline": that is the driver's kernel service.
        if (Get-Service EcholineSvc -ErrorAction SilentlyContinue) { Stop-Service EcholineSvc -Force -ErrorAction SilentlyContinue; sc.exe delete EcholineSvc | Out-Null; Start-Sleep 1 }
        New-Item -ItemType Directory C:\vcable\svc -Force | Out-Null
    }
    Copy-Item -ToSession $session -Path (Join-Path $root 'out\tools\echoline.exe') -Destination C:\vcable\svc\echoline.exe -Force
    Copy-Item -ToSession $session -Path (Join-Path $root 'out\tools\echoline.exe') -Destination C:\vcable\echoline.exe -Force
    Copy-Item -ToSession $session -Path (Join-Path $root 'out\tools\echoline_test.exe') -Destination C:\vcable\echoline_test.exe -Force

    $r = Invoke-Command -Session $session { & C:\vcable\svc\echoline.exe service 2>&1 | Out-String; $LASTEXITCODE }
    Check "'echoline service' outside the service manager explains itself" ($r[-1] -eq 1 -and $r[0] -match 'started by Windows') $r[0].Trim()

    $state = Invoke-Command -Session $session {
        if ((sc.exe qc Echoline | Out-String) -notmatch 'KERNEL_DRIVER') { throw 'the driver service Echoline looks wrong; not continuing' }
        $out = sc.exe create EcholineSvc binPath= '"C:\vcable\svc\echoline.exe" service' start= demand obj= LocalSystem DisplayName= 'Echoline Service'
        if ($LASTEXITCODE -ne 0) { throw "sc create failed: $out" }
        Start-Service EcholineSvc
        (Get-Service EcholineSvc).Status.ToString()
    }
    Check 'service starts as LocalSystem' ($state -eq 'Running') $state

    $r = Pipe '{"verb":"version"}'
    Check 'version' ($r.ok -and $r.protocolVersion -eq 1 -and $r.serviceVersion) "protocol $($r.protocolVersion), service $($r.serviceVersion)"

    $r = Pipe '{"verb":"list"}'
    Check 'list' ($r.ok -and @($r.cables).Count -ge 1) (@($r.cables | ForEach-Object name) -join ', ')

    $r = Pipe '{"verb":"add","name":"Svc","sampleRate":96000,"bitsPerSample":24,"channels":6}'
    WaitEndpoint 'Output (Svc)'
    $id = @($r.cables)[0].instanceId
    $lb = Loopback $id
    Check 'add Svc (96 kHz / 24 / 6 ch) through the service' ($r.ok -and -not $r.warning -and $lb -match 'RESULT: PASS' -and $lb -match '96000 Hz, 32-bit PCM, 6 ch') "$id | $lb $($r.error)$($r.warning)"

    $r = Pipe '{"verb":"set","cable":"Svc","sampleRate":44100,"bitsPerSample":16,"channels":2}'
    WaitEndpoint 'Output (Svc)'
    $lb = Loopback $id
    Check 'set 44.1 kHz / 16 / 2 ch through the service' ($r.ok -and -not $r.warning -and $lb -match 'RESULT: PASS' -and $lb -match '44100 Hz, 16-bit') "$lb $($r.error)$($r.warning)"

    $r = Pipe '{"verb":"rename","cable":"Svc","name":"SvcR"}'
    WaitEndpoint 'Input (SvcR)'
    Check 'rename Svc -> SvcR' ($r.ok -and (Endpoints) -contains 'Input (SvcR)') "$($r.error)"

    $r = Pipe '{"verb":"restart","cable":"SvcR"}'
    WaitEndpoint 'Output (SvcR)'
    $lb = Loopback $id
    Check 'restart, then loopback' ($r.ok -and $lb -match 'RESULT: PASS') "$lb $($r.error)"

    # The GUI's settings dialog: a new name and a new format in one request.
    $r = Pipe '{"verb":"set","cable":"SvcR","name":"SvcG","sampleRate":48000,"bitsPerSample":32,"channels":2,"safetyFrames":4}'
    WaitEndpoint 'Output (SvcG)'
    $lb = Loopback $id
    $ep = Endpoints
    Check 'set with a new name and format at once (GUI dialog)' ($r.ok -and -not $r.warning -and $ep -contains 'Input (SvcG)' -and $ep -notcontains 'Input (SvcR)' -and $lb -match 'RESULT: PASS' -and $lb -match '48000 Hz, 32-bit float') "$lb $($r.error)$($r.warning)"
    $r = Pipe '{"verb":"rename","cable":"SvcG","name":"SvcR"}'
    WaitEndpoint 'Input (SvcR)'

    $r = Pipe '{"verb":"disable","cable":"SvcR"}'
    Start-Sleep 2
    Check 'disable removes the endpoints' ($r.ok -and (Endpoints) -notcontains 'Input (SvcR)') "$($r.error)"
    $r = Pipe '{"verb":"enable","cable":"SvcR"}'
    WaitEndpoint 'Input (SvcR)'
    Check 'enable brings them back' ($r.ok -and (Endpoints) -contains 'Input (SvcR)') "$($r.error)"

    foreach ($bad in @(
            @('{"verb":"install-driver","cable":"C:\\x.inf"}', 'Unknown request'),
            @('{"verb":"list","path":"C:\\x.inf"}', 'not valid'),
            @('{"verb":"add","name":"SvcR"}', 'already'),
            @('{"verb":"set","cable":"SvcR","sampleRate":22050}', 'Sample rate'),
            @('{"verb":"update","version":"1.2.0"}', 'not signed'))) {
        $r = Pipe $bad[0]
        Check "refused: $($bad[0])" (-not $r.ok -and $r.error -match $bad[1]) $r.error
    }

    $r = Pipe '{"verb":"remove","cable":"SvcR"}'
    Start-Sleep 1
    Check 'remove SvcR' ($r.ok -and (Endpoints) -notcontains 'Input (SvcR)') "$($r.error)"

    # --- The CLI through the service (what a standard user's echoline does) --------------------
    $r = EchoCli 'add', 'Cli', '--via-service'
    WaitEndpoint 'Output (Cli)'
    Check 'CLI: add Cli --via-service' ($r.Rc -in 0, 3 -and $r.Text -match "Added 'Cli'" -and (Endpoints) -contains 'Input (Cli)') $r.Text
    $cid = if ($r.Text -match '\((ROOT\\[^)]+)\)') { $Matches[1] } else { '' }
    $r = EchoCli 'set', 'Cli', '--rate', '96000', '--via-service'
    WaitEndpoint 'Output (Cli)'
    $lb = Loopback $cid
    Check 'CLI: set --rate 96000 --via-service' ($r.Rc -in 0, 3 -and $r.Text -notmatch 'warning' -and $lb -match 'RESULT: PASS' -and $lb -match '96000 Hz') "$($r.Text) | $lb"
    $r = EchoCli 'rename', 'Cli', 'CliR', '--via-service'
    WaitEndpoint 'Input (CliR)'
    Check 'CLI: rename --via-service' ($r.Rc -in 0, 3 -and (Endpoints) -contains 'Input (CliR)') $r.Text
    $r = EchoCli 'restart', 'CliR', '--via-service'
    Check 'CLI: restart --via-service' ($r.Rc -eq 0 -and $r.Text -match 'Restarted') $r.Text
    $r = EchoCli 'list', '--via-service'
    Check 'CLI: list --via-service' ($r.Rc -eq 0 -and $r.Text -match '(?m)^CliR\s+\S+\s+96000 Hz') ($r.Text -split "`n" | Where-Object { $_ -match '^CliR' })
    $r = EchoCli 'remove', 'Nope', '--via-service'
    Check 'CLI: an error from the service is exit 1 with its message' ($r.Rc -eq 1 -and $r.Text -match 'No cable named') $r.Text
    $r = EchoCli 'install-driver', 'C:\x.inf', '--via-service'
    Check 'CLI: install-driver never goes through the service' ($r.Rc -eq 2) ($r.Text -split "`n")[0]
    $r = EchoCli 'remove', 'CliR', '--via-service'
    Start-Sleep 1
    Check 'CLI: remove --via-service' ($r.Rc -in 0, 3 -and (Endpoints) -notcontains 'Input (CliR)') $r.Text

    $events = Invoke-Command -Session $session { @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; ProviderName = 'Echoline' } -MaxEvents 30 -ErrorAction SilentlyContinue | ForEach-Object Message) }
    Check 'Event Log records the start and each request with the user' (($events -match 'started').Count -ge 1 -and ($events -match '"verb":"add"').Count -ge 1 -and ($events -match '^[^?]+\\[^:]+: \{').Count -ge 1) "$($events.Count) entries; e.g. $(@($events -match '"verb":"add"')[0])"

    $squat = Invoke-Command -Session $session { $t = (& C:\vcable\echoline.exe service --console 2>&1 | ForEach-Object { "$_" }) -join ' '; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } }
    Check "a second server ('service --console') cannot take the pipe" ($squat.Rc -eq 1 -and $squat.Text -match 'cannot open the service pipe') $squat.Text

    $state = Invoke-Command -Session $session { Stop-Service EcholineSvc; (Get-Service EcholineSvc).Status.ToString() }
    Check 'service stops' ($state -eq 'Stopped') $state
    $r = EchoCli 'list', '--via-service'
    Check 'CLI: service stopped -> clear message, exit 1' ($r.Rc -eq 1 -and $r.Text -match 'not running') ($r.Text -split "`n")[0]

    $lb = Invoke-Command -Session $session { $t = & C:\vcable\echoline_test.exe --seconds 3 --exclusive 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join '' }
    Check 'the first cable still works' ($lb -match 'PASS') $lb
}
finally {
    try {
        Invoke-Command -Session $session {
            if (Get-Service EcholineSvc -ErrorAction SilentlyContinue) { Stop-Service EcholineSvc -Force -ErrorAction SilentlyContinue; sc.exe delete EcholineSvc | Out-Null }
            foreach ($n in 'Svc', 'SvcR', 'SvcG', 'Cli', 'CliR') { & C:\vcable\echoline.exe remove $n 2>&1 | Out-Null }
        }
    } catch { }
    Remove-PSSession $session -ErrorAction SilentlyContinue
}
$log -join "`n" | Set-Content (Join-Path $root 'out\vm\last-service-report.txt')
if ($fails) { Write-Host "`nSERVICE RESULT: FAIL ($fails check(s)) - see out\vm\last-service-report.txt" -ForegroundColor Red; exit 1 }
Write-Host "`nSERVICE RESULT: PASS" -ForegroundColor Green
