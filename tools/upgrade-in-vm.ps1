# HOST script (elevated PowerShell on YOUR PC). Upgrade check in the VM: installs release -From
# (e.g. out\Echoline-1.1.0, before the service existed), adds a second cable, installs release -To
# over it, and checks that the cables, their format and the app survive, that EcholineSvc is
# registered and answers, and that its update request is refused while GitHub's latest is not
# newer. Then uninstalls and restores the VM's usual one-cable setup.
# Report: out\vm\last-upgrade-report.txt
#Requires -RunAsAdministrator
param([string]$VMName = 'VCable-Test', [string]$From = 'out\Echoline-1.1.0', [string]$To = 'out\Echoline-1.2.0')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
$fromDir = Join-Path $root $From
$toDir = Join-Path $root $To
foreach ($d in $fromDir, $toDir) { if (-not (Test-Path "$d\Install.ps1")) { throw "No release in $d" } }
$fromVer = (Get-Content "$fromDir\VERSION.txt" -TotalCount 1).Trim()
$toVer = (Get-Content "$toDir\VERSION.txt" -TotalCount 1).Trim()

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))
$log = New-Object System.Collections.Generic.List[string]
$fails = 0
$exe = 'C:\Program Files\Echoline\echoline.exe'

function Check([string]$what, [bool]$ok, [string]$detail = '') {
    $script:fails += [int](-not $ok)
    Write-Host ("  {0}  {1}  {2}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $what, $detail) -ForegroundColor $(if ($ok) { 'Green' } else { 'Red' })
    $log.Add("[$(if ($ok) { 'PASS' } else { 'FAIL' })] $what $detail")
}
function InVM([scriptblock]$sb, [object[]]$argList = @()) { Invoke-Command -Session $script:session -ScriptBlock $sb -ArgumentList $argList }
function InstallRelease([string]$dir) {
    $r = InVM { param($d) $t = (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$d\Install.ps1" -Yes 2>&1 | ForEach-Object { "$_" }) -join "`n"; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } } @($dir)
    $log.Add("> $dir\Install.ps1 -Yes (exit $($r.Rc))`n$($r.Text)")
    $r
}
function EchoCmd([string[]]$a) {
    $r = InVM { param($e, $a) $t = (& $e @a 2>&1 | ForEach-Object { "$_" }) -join "`n"; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } } @($exe, $a)
    $log.Add("> echoline $($a -join ' ') (exit $($r.Rc))`n$($r.Text)")
    $r
}
function Probe([string]$name) {
    InVM { param($n) $t = & C:\vcable\echoline_test.exe --seconds 3 --exclusive --render "Input ($n)" --capture "Output ($n)" 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT|Playback device format' }) -join ' | ' } @($name)
}
function Pipe([string]$json) {
    InVM {
        param($j)
        $p = New-Object System.IO.Pipes.NamedPipeClientStream('.', 'Echoline', 'InOut', 'None', 'Identification')
        try { $p.Connect(5000); $w = New-Object System.IO.StreamWriter($p); $w.WriteLine($j); $w.Flush(); (New-Object System.IO.StreamReader($p)).ReadLine() }
        catch { "error: $($_.Exception.Message)" } finally { $p.Dispose() }
    } @($json)
}

$script:session = New-PSSession -VMName $VMName -Credential $cred
try {
    Check 'VM has the driver service and no Echoline install' ((InVM { (sc.exe qc Echoline | Out-String) -match 'KERNEL_DRIVER' -and -not (Test-Path 'C:\Program Files\Echoline') }))
    InVM { Remove-Item C:\vcable\up -Recurse -Force -ErrorAction SilentlyContinue; New-Item -ItemType Directory C:\vcable\up\from, C:\vcable\up\to -Force | Out-Null }
    Copy-Item -ToSession $session -Path "$fromDir\*" -Destination C:\vcable\up\from -Recurse -Force
    Copy-Item -ToSession $session -Path "$toDir\*" -Destination C:\vcable\up\to -Recurse -Force

    # --- the old version, with a second cable in a non-default format
    $r = InstallRelease 'C:\vcable\up\from'
    Check "install $fromVer" ($r.Rc -in 0, 3) ''
    $r = EchoCmd 'add', 'Keep', '--rate', '96000', '--bits', '24', '--ch', '6'
    Start-Sleep 5
    Check "$fromVer`: add Keep (96 kHz / 24 / 6 ch)" ($r.Rc -in 0, 3) $r.Text.Split("`n")[0]
    $hasSvc = InVM { [bool](Get-Service EcholineSvc -ErrorAction SilentlyContinue) }
    $wantSvc = [version]$fromVer -ge [version]'1.2.0'   # the service came with 1.2.0
    Check "$fromVer $(if ($wantSvc) { 'has' } else { 'has no' }) EcholineSvc" ($hasSvc -eq $wantSvc)

    # --- upgrade
    $r = InstallRelease 'C:\vcable\up\to'
    Check "install $toVer over $fromVer" ($r.Rc -in 0, 3 -and $r.Text -match 'EcholineSvc is Running') (($r.Text -split "`n" | Where-Object { $_ -match 'EcholineSvc is|Keeping' }) -join ' | ')
    $v = InVM { (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Echoline').DisplayVersion }
    $fv = InVM { param($e) (Get-Item $e).VersionInfo.ProductVersion } @($exe)
    Check "Settings > Apps and echoline.exe say $toVer" ($v -eq $toVer -and $fv -like "$toVer*") "apps: $v, exe: $fv"
    $drv = InVM { (Get-PnpDevice -PresentOnly | Where-Object { $_.HardwareID -contains 'ROOT\VirtualAudioCable' } | ForEach-Object { (Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_DriverVersion).Data } | Sort-Object -Unique) -join ',' }
    Check "both cables run driver $toVer.0" ($drv -eq "$toVer.0") $drv
    $l = EchoCmd 'list'
    Check 'both cables kept, with their formats' ($l.Text -match '(?m)^CABLE\s+Running' -and $l.Text -match '(?m)^Keep\s+Running\s+96000 Hz 24-bit 6ch') (($l.Text -split "`n" | Select-Object -Skip 1) -join ' | ')
    foreach ($n in 'CABLE', 'Keep') { $p = Probe $n; Check "$n loops back after the upgrade" ($p -match 'RESULT: PASS') $p }
    $ver = Pipe '{"verb":"version"}'
    Check 'EcholineSvc answers' ($ver -match '"ok":true' -and $ver -match "`"serviceVersion`":`"$toVer`"") $ver
    $l = EchoCmd 'list', '--via-service'
    Check 'CLI through the service' ($l.Rc -eq 0 -and $l.Text -match '(?m)^Keep\s') ''
    # The service's updater against the real GitHub: the latest published release is not newer than this.
    $u = Pipe "{`"verb`":`"update`",`"version`":`"$toVer`"}"
    Check "update request refused while GitHub's latest is not newer" ($u -match '"ok":false' -and ($u -match 'not newer|not the latest|already installed|no Echoline release' -or $u -match 'download')) $u
}
finally {
    try {
        EchoCmd 'remove', 'Keep' | Out-Null
        $r = InVM { $t = (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:\Program Files\Echoline\Uninstall.ps1' -KeepTestMode 2>&1 | Out-String); [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } }
        $log.Add("> Uninstall.ps1 -KeepTestMode (exit $($r.Rc))`n$($r.Text)")
        Check 'uninstall' ($r.Rc -in 0, 3) (($r.Text -split "`n" | Where-Object { $_ -match 'Removed|uninstalled' }) -join ' | ')
        InVM { Remove-Item C:\vcable\up -Recurse -Force -ErrorAction SilentlyContinue }
    } catch { Check 'cleanup' $false $_.Exception.Message }
    Remove-PSSession $script:session -ErrorAction SilentlyContinue
}

Write-Host "`nRestoring the VM's test setup..."
$restore = & (Join-Path $PSScriptRoot 'install-in-vm.ps1') -VMName $VMName -Configuration Release 2>&1 | Out-String
$log.Add("--- restore ---`n$restore")
$script:session = New-PSSession -VMName $VMName -Credential $cred
try {
    $lb = InVM { $t = & C:\vcable\echoline_test.exe --seconds 3 --exclusive 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join '' }
    Check 'VM restored: one cable loops back' ($lb -match 'PASS') $lb
} finally { Remove-PSSession $script:session -ErrorAction SilentlyContinue }

$log -join "`n" | Set-Content (Join-Path $root 'out\vm\last-upgrade-report.txt')
if ($fails) { Write-Host "`nUPGRADE RESULT: FAIL ($fails check(s)) - see out\vm\last-upgrade-report.txt" -ForegroundColor Red; exit 1 }
Write-Host "`nUPGRADE RESULT: PASS" -ForegroundColor Green
