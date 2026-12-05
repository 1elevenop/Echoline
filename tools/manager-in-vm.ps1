# HOST script (elevated PowerShell on YOUR PC). M4 check: runs the echoline CLI inside the VM
# through every command and checks the result each time. The driver package must already be
# in the VM's driver store (run install-in-vm.ps1 once). Starts and ends with one cable.
# Report: out\vm\last-manager-report.txt
#Requires -RunAsAdministrator
param([string]$VMName = 'VCable-Test')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
& (Join-Path $PSScriptRoot 'build-manager.ps1') -NoTest
& (Join-Path $PSScriptRoot 'build-tester.ps1')

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))
$session = New-PSSession -VMName $VMName -Credential $cred
$log = New-Object System.Collections.Generic.List[string]
$fails = 0

function V([string[]]$a) {
    $r = Invoke-Command -Session $session -ArgumentList (,$a) { param($a) $t = (& C:\vcable\echoline.exe @a 2>&1 | ForEach-Object { "$_" }) -join "`n"; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } }
    $log.Add("> echoline $($a -join ' ')  (exit $($r.Rc))`n$($r.Text)")
    $r
}
function Endpoints { Invoke-Command -Session $session { @(Get-PnpDevice -Class AudioEndpoint -PresentOnly | Where-Object Status -eq 'OK' | ForEach-Object FriendlyName) } }
# Endpoints appear a few seconds after the device starts: wait up to 20 s for $want.
function WaitEndpoint([string]$want) { for ($i = 0; $i -lt 20; $i++) { if ((Endpoints) -contains $want) { return }; Start-Sleep 1 } }
function Check([string]$what, [bool]$ok, [string]$detail = '') {
    $script:fails += [int](-not $ok)
    Write-Host ("  {0}  {1}  {2}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $what, $detail) -ForegroundColor $(if ($ok) { 'Green' } else { 'Red' })
    $log.Add("[$(if ($ok) { 'PASS' } else { 'FAIL' })] $what $detail")
}
function Loopback([string]$dev) {
    Invoke-Command -Session $session -ArgumentList $dev { param($d) $t = & C:\vcable\echoline_test.exe --seconds 5 --exclusive --device $d 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join '' }
}

try {
    Copy-Item -ToSession $session -Path (Join-Path $root 'out\tools\echoline.exe') -Destination C:\vcable\echoline.exe -Force
    Copy-Item -ToSession $session -Path (Join-Path $root 'out\tools\echoline_test.exe') -Destination C:\vcable\echoline_test.exe -Force

    $r = V 'list'
    Check 'list' ($r.Rc -eq 0 -and $r.Text -match 'CABLE') ($r.Text -split "`n" | Select-Object -Skip 1 -First 1)

    $r = V 'add', 'Game', '--safety', '96'
    WaitEndpoint 'Input (Game)'
    $ep = Endpoints
    Check 'add Game --safety 96' ($r.Rc -eq 0 -and $ep -contains 'Input (Game)' -and $ep -contains 'Output (Game)') "endpoints: $($ep -join ', ')"
    $id = (V 'list').Text -split "`n" | Where-Object { $_ -match '^Game\s' } | ForEach-Object { ($_.Trim() -split '\s+')[-1] }
    Check 'list shows Game with safety 96' ([bool]((V 'list').Text -match '(?m)^Game\s+Running .* 96 ')) "id $id"
    WaitEndpoint 'Output (Game)'
    $lb = Loopback $id
    Check 'Game loops back bit-exact' ($lb -match 'PASS') $lb

    $r = V 'add', 'game'
    Check 'add duplicate name is refused' ($r.Rc -eq 1 -and $r.Text -match 'already exists') $r.Text.Trim()

    $r = V 'add', 'Bad', '--rate', '22050'
    Check 'add unsupported format is refused' ($r.Rc -eq 1) $r.Text.Trim()

    $r = V 'rename', 'Game', 'Music'
    WaitEndpoint 'Input (Music)'
    $ep = Endpoints
    Check 'rename Game -> Music' ($r.Rc -in 0, 3 -and $ep -contains 'Input (Music)' -and $ep -notcontains 'Input (Game)') "endpoints: $($ep -join ', ')"

    $r = V 'set', 'Music', '--safety', '200'
    Check 'set --safety 200' ($r.Rc -in 0, 3 -and (V 'list').Text -match '(?m)^Music\s+\S+\s.* 200 ') $r.Text.Trim()

    # M6: a format change restarts the cable and updates Windows' cached device format.
    $r = V 'set', 'Music', '--rate', '96000', '--bits', '24', '--ch', '6'
    WaitEndpoint 'Input (Music)'
    $t = Invoke-Command -Session $session -ArgumentList $id { param($d) & C:\vcable\echoline_test.exe --seconds 5 --exclusive --device $d 2>&1 | Out-String }
    $devFmts = @($t -split "`n" | Where-Object { $_ -match '(Playback|Recording) device format' } | ForEach-Object { ($_ -replace '^.*:\s*', '').Trim() })
    $ok = $r.Rc -in 0, 3 -and $r.Text -notmatch 'warning' -and $devFmts.Count -eq 2 -and @($devFmts | Where-Object { $_ -ne '96000 Hz, 32-bit PCM, 6 ch' }).Count -eq 0 -and $t -match 'RESULT: PASS'
    Check 'set --rate 96000 --bits 24 --ch 6 (Windows format + loopback)' $ok "$($devFmts -join ' / '); $(($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join '')"

    $r = V 'set', 'Music', '--rate', '48000', '--bits', '32', '--ch', '2'
    WaitEndpoint 'Input (Music)'
    $t = Invoke-Command -Session $session -ArgumentList $id { param($d) & C:\vcable\echoline_test.exe --seconds 5 --exclusive --device $d 2>&1 | Out-String }
    Check 'set --bits 32 (float), loopback' ($r.Rc -in 0, 3 -and $r.Text -notmatch 'warning' -and $t -match '32-bit float, 2 ch' -and $t -match 'RESULT: PASS') "$(($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join '')"

    $r = V 'set', 'Music', '--rate', '48000', '--bits', '16', '--ch', '2'
    WaitEndpoint 'Input (Music)'

    $r = V 'restart', 'Music'
    WaitEndpoint 'Input (Music)'
    $lb = Loopback $id
    Check 'restart, then loopback' ($r.Rc -in 0, 3 -and $lb -match 'PASS') $lb

    # An open level-meter handle (GUI, echoline status) must not block a restart (no reboot).
    $r = Invoke-Command -Session $session {
        $p = Start-Process C:\vcable\echoline.exe -ArgumentList 'status', 'Music', '--seconds', '8' -PassThru -WindowStyle Hidden -RedirectStandardOutput C:\vcable\st.txt
        Start-Sleep 3
        $t = & C:\vcable\echoline.exe restart Music 2>&1 | Out-String
        $rc = $LASTEXITCODE
        $p.WaitForExit()
        [pscustomobject]@{ Rc = $rc; Text = $t }
    }
    Check 'restart while the meters are read (no reboot needed)' ($r.Rc -eq 0) $r.Text.Trim()

    $r = V 'remove', 'Music'
    $ep = Endpoints
    Check 'remove Music' ($r.Rc -in 0, 3 -and $ep -notcontains 'Input (Music)') "endpoints: $($ep -join ', ')"

    $r = V 'remove', 'NoSuchCable'
    Check 'remove unknown name fails cleanly' ($r.Rc -eq 1 -and $r.Text -match 'No cable named') $r.Text.Trim()

    $lb = Invoke-Command -Session $session { $t = & C:\vcable\echoline_test.exe --seconds 5 --exclusive 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join '' }
    Check 'the first cable still works' ($lb -match 'PASS') $lb
}
finally {
    # Leave exactly the original cable: remove anything this run may have left behind.
    try { Invoke-Command -Session $session { foreach ($n in 'Game', 'Music', 'game', 'Bad') { & C:\vcable\echoline.exe remove $n 2>&1 | Out-Null } } } catch { }
    Remove-PSSession $session -ErrorAction SilentlyContinue
}
$log -join "`n" | Set-Content (Join-Path $root 'out\vm\last-manager-report.txt')
if ($fails) { Write-Host "`nMANAGER RESULT: FAIL ($fails check(s)) - see out\vm\last-manager-report.txt" -ForegroundColor Red; exit 1 }
Write-Host "`nMANAGER RESULT: PASS" -ForegroundColor Green
