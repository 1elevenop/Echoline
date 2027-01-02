# HOST script (elevated PowerShell on YOUR PC). M9 step 9: Echoline as a real standard user.
#   1. installs the test release (out\m9-release; built by installer-in-vm.ps1 or here) in the VM;
#   2. creates a temporary standard user, signs it in to the VM console (autologon + restart), so
#      its processes have the INTERACTIVE group and a medium-integrity token, like a real user;
#   3. as that user: echoline list/add/set/rename/restart/remove go through the service and work;
#      install-driver is refused; a bad value is refused by the service; the Event Log names the user;
#   4. the same user from a non-interactive (batch) logon is refused by the pipe;
#   5. EcholineManager.exe starts without a UAC prompt as that user, shows the cable, and its
#      Restart button (clicked through UI Automation) restarts the cable through the service;
#   6. puts everything back: autologon as before, user deleted, Echoline uninstalled, the VM's
#      usual one-cable test setup restored, VM restarted.
# With -Release out\Echoline-<old> -UpdateTo <new>: installs that old release and, after the sign-in,
# updates it in the app as the standard user (Settings > Check now > Install). <new> must be GitHub's
# latest release. Steps 3-5 then test the updated version.
# Report: out\vm\last-standarduser-report.txt
#Requires -RunAsAdministrator
param([string]$VMName = 'VCable-Test', [switch]$NoBuild, [string]$Release, [string]$UpdateTo)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
if ($UpdateTo -and -not $Release) { throw '-UpdateTo needs -Release <folder of the old release>.' }
$rel = Join-Path $root $(if ($Release) { $Release } else { 'out\m9-release' })
if ($Release) { if (-not (Test-Path "$rel\Install.ps1")) { throw "No release in $rel" } }
elseif (-not $NoBuild-or -not (Test-Path "$rel\Install.ps1")) { & (Join-Path $PSScriptRoot 'make-release.ps1') -OutDir $rel }

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))
$log = New-Object System.Collections.Generic.List[string]
$fails = 0
$std = 'EchoStd'
# Throwaway password for the temporary VM-only account; it is deleted at the end.
$stdPass = -join ((48..57) + (65..90) + (97..122) | Get-Random -Count 20 | ForEach-Object { [char]$_ }) + '!a1'
$exe = 'C:\Program Files\Echoline\echoline.exe'
$gui = 'C:\Program Files\Echoline\EcholineManager.exe'

function Check([string]$what, [bool]$ok, [string]$detail = '') {
    $script:fails += [int](-not $ok)
    Write-Host ("  {0}  {1}  {2}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $what, $detail) -ForegroundColor $(if ($ok) { 'Green' } else { 'Red' })
    $log.Add("[$(if ($ok) { 'PASS' } else { 'FAIL' })] $what $detail")
}
function Connect {
    for ($i = 0; $i -lt 60; $i++) {
        try { return New-PSSession -VMName $VMName -Credential $cred -ErrorAction Stop } catch { Start-Sleep 5 }
    }
    throw "No PowerShell Direct session to $VMName"
}
# A normal Windows restart (files and registry written to disk first). A hard VM reset loses changes
# made just before it, like the autologon settings or freshly copied files.
function Restart-Guest {
    $before = InVM { (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
    InVM { Restart-Computer -Force }
    Remove-PSSession $script:session -ErrorAction SilentlyContinue
    Start-Sleep 20
    for ($i = 0; $i -lt 60; $i++) {
        $script:session = Connect
        $now = InVM { (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
        if ($now -ne $before) { return }
        Remove-PSSession $script:session -ErrorAction SilentlyContinue
        Start-Sleep 5
    }
    throw 'The VM did not restart.'
}
function InVM([scriptblock]$sb, [object[]]$argList = @()) { Invoke-Command -Session $script:session -ScriptBlock $sb -ArgumentList $argList }

# Runs a command line as the standard user. 'Interactive': in its console session (INTERACTIVE group).
# 'Batch': a separate non-interactive logon with its password. Returns exit code and output.
function AsStd([string]$cmdline, [string]$logon = 'Interactive', [int]$timeout = 240) {
    $r = InVM {
        param($cmdline, $logon, $u, $p, $timeout)
        $dir = 'C:\vcable\std'
        $id = [guid]::NewGuid().ToString('N').Substring(0, 8)
        $out = "$dir\out-$id.txt"
        Set-Content "$dir\run-$id.cmd" "@echo off`r`n$cmdline > `"$out`" 2>&1`r`n>> `"$out`" echo EXIT=%errorlevel%" -Encoding Ascii
        $act = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument "/c `"$dir\run-$id.cmd`""
        $name = "EcholineStd-$id"
        if ($logon -eq 'Interactive') {
            $prn = New-ScheduledTaskPrincipal -UserId $u -LogonType Interactive -RunLevel Limited
            Register-ScheduledTask -TaskName $name -Action $act -Principal $prn -Force | Out-Null
        } else {
            Register-ScheduledTask -TaskName $name -Action $act -User $u -Password $p -RunLevel Limited -Force | Out-Null
        }
        Start-ScheduledTask -TaskName $name
        for ($i = 0; $i -lt $timeout -and -not ((Test-Path $out) -and (Select-String -Path $out -Pattern '^EXIT=' -Quiet)); $i++) { Start-Sleep 1 }
        $info = Get-ScheduledTaskInfo -TaskName $name
        Unregister-ScheduledTask -TaskName $name -Confirm:$false
        $t = if (Test-Path $out) { (Get-Content $out) -join "`n" } else { "(no output; task result $($info.LastTaskResult))" }
        $rc = if ($t -match 'EXIT=(-?\d+)') { [int]$Matches[1] } else { -1 }
        [pscustomobject]@{ Rc = $rc; Text = ($t -replace '(?m)^EXIT=-?\d+\s*$', '').Trim() }
    } @($cmdline, $logon, $std, $stdPass, $timeout)
    $log.Add("> [$std/$logon] $cmdline  (exit $($r.Rc))`n$($r.Text)")
    $r
}
function Endpoints { InVM { @(Get-PnpDevice -Class AudioEndpoint -PresentOnly | Where-Object Status -eq 'OK' | ForEach-Object FriendlyName) } }
function WaitEndpoint([string]$want) { for ($i = 0; $i -lt 20; $i++) { if ((Endpoints) -contains $want) { return }; Start-Sleep 1 } }
function Probe([string]$name) {
    InVM { param($n) $t = & C:\vcable\echoline_test.exe --seconds 3 --exclusive --render "Input ($n)" --capture "Output ($n)" 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT|Playback device format' }) -join ' | ' } @($name)
}
function Events { InVM { @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; ProviderName = 'Echoline' } -MaxEvents 60 -ErrorAction SilentlyContinue | ForEach-Object Message) } }

# Grants or removes SeBatchLogonRight for one local account (the VM gives standard users none).
$lsaRight = {
    param($u, $grant)
    if (-not ('EchoLsa' -as [type])) {
        Add-Type @'
using System; using System.Runtime.InteropServices;
public static class EchoLsa {
    [StructLayout(LayoutKind.Sequential)] struct US { public ushort Len, Max; public IntPtr Buf; }
    [StructLayout(LayoutKind.Sequential)] struct OA { public int Len; public IntPtr Root, Name; public int Attr; public IntPtr Sd, Qos; }
    [DllImport("advapi32")] static extern uint LsaOpenPolicy(IntPtr sys, ref OA oa, int access, out IntPtr h);
    [DllImport("advapi32")] static extern uint LsaAddAccountRights(IntPtr h, byte[] sid, US[] r, int n);
    [DllImport("advapi32")] static extern uint LsaRemoveAccountRights(IntPtr h, byte[] sid, bool all, US[] r, int n);
    [DllImport("advapi32")] static extern uint LsaClose(IntPtr h);
    [DllImport("advapi32")] static extern int LsaNtStatusToWinError(uint s);
    public static int Set(byte[] sid, string right, bool grant) {
        var oa = new OA(); IntPtr h;
        uint s = LsaOpenPolicy(IntPtr.Zero, ref oa, 0x811, out h);
        if (s != 0) return LsaNtStatusToWinError(s);
        var us = new US { Len = (ushort)(right.Length * 2), Max = (ushort)(right.Length * 2 + 2), Buf = Marshal.StringToHGlobalUni(right) };
        try { s = grant ? LsaAddAccountRights(h, sid, new[] { us }, 1) : LsaRemoveAccountRights(h, sid, false, new[] { us }, 1); }
        finally { Marshal.FreeHGlobal(us.Buf); LsaClose(h); }
        return LsaNtStatusToWinError(s);
    }
}
'@
    }
    $lu = Get-LocalUser $u -ErrorAction SilentlyContinue
    if (-not $lu) { return }
    $b = New-Object byte[] $lu.SID.BinaryLength; $lu.SID.GetBinaryForm($b, 0)
    $rc = [EchoLsa]::Set($b, 'SeBatchLogonRight', $grant)
    if ($rc -ne 0 -and $grant) { throw "LsaAddAccountRights failed ($rc)" }
}

# UI Automation, run as the standard user in its session: finds the Echoline window, reports what
# it shows, and clicks the first cable's Restart button.
$uiaScript = @'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [System.Windows.Automation.AutomationElement]
$p = $null
for ($i = 0; $i -lt 40 -and -not $p; $i++) { $p = Get-Process EcholineManager -ErrorAction SilentlyContinue | Select-Object -First 1; if (-not $p) { Start-Sleep 1 } }
if (-not $p) { 'NOPROCESS'; exit 1 }
$cond = New-Object System.Windows.Automation.PropertyCondition($A::ProcessIdProperty, $p.Id)
$win = $null
for ($i = 0; $i -lt 40 -and -not $win; $i++) { $win = $A::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Children, $cond); if (-not $win) { Start-Sleep 1 } }
if (-not $win) { "NOWINDOW pid=$($p.Id)"; exit 1 }
Start-Sleep 3
$names = @($win.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { $_.Current.Name })
"PID=$($p.Id)"
"TITLE=$($win.Current.Name)"
"HASCABLE=$($names -contains 'CABLE')"
$bc = New-Object System.Windows.Automation.AndCondition(
    (New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, 'Restart')),
    (New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)))
$btn = $win.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $bc)
if (-not $btn) { 'NORESTART'; exit 1 }
$btn.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
'CLICKED'
Start-Sleep 12
$status = @($win.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -match 'Restart' })
"STATUS=$($status -join ' / ')"
'@

function Start-StdGui {
    InVM {
        param($u, $g)
        $act = New-ScheduledTaskAction -Execute $g
        $prn = New-ScheduledTaskPrincipal -UserId $u -LogonType Interactive -RunLevel Limited
        Register-ScheduledTask -TaskName 'EcholineStdGui' -Action $act -Principal $prn -Force | Out-Null
        Start-ScheduledTask 'EcholineStdGui'
    } @($std, $gui)
}
function Stop-StdGui {
    InVM { Unregister-ScheduledTask 'EcholineStdGui' -Confirm:$false -ErrorAction SilentlyContinue; Get-Process EcholineManager -ErrorAction SilentlyContinue | Stop-Process -Force }
}

# Back to the usual test state: no installed app, one cable from the VM bundle. Runs even after a failure.
function Restore-TestSetup {
    Write-Host "`nRestoring the VM's test setup..."
    try {
        $script:session = Connect
        InVM { if (Test-Path 'C:\Program Files\Echoline') { Remove-Item 'C:\Program Files\Echoline' -Recurse -Force -ErrorAction SilentlyContinue } }
        Remove-PSSession $script:session -ErrorAction SilentlyContinue
        $restore = & (Join-Path $PSScriptRoot 'install-in-vm.ps1') -VMName $VMName -Configuration Release 2>&1 | Out-String
        $log.Add("--- restore ---`n$restore")
        $script:session = Connect
        $left = InVM { param($u) [pscustomobject]@{ User = [bool](Get-LocalUser $u -ErrorAction SilentlyContinue); Svc = [bool](Get-Service EcholineSvc -ErrorAction SilentlyContinue); Dir = (Test-Path 'C:\Program Files\Echoline'); Auto = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon').DefaultUserName; Pl = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\PasswordLess\Device' -ErrorAction SilentlyContinue).DevicePasswordLessBuildVersion } } @($std)
        $lb = InVM { $t = & C:\vcable\echoline_test.exe --seconds 3 --exclusive 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join '' }
        Check 'VM restored: user and app gone, autologon and sign-in setting as before, one cable loops back' (-not $left.User -and -not $left.Svc -and -not $left.Dir -and $left.Auto -ne $std -and $lb -match 'PASS') "user $($left.User), svc $($left.Svc), folder $($left.Dir), autologon '$($left.Auto)', passwordless $($left.Pl), $lb"
    }
    catch { Check 'VM restored' $false $_.Exception.Message }
    finally { Remove-PSSession $script:session -ErrorAction SilentlyContinue }
}

$session = Connect
$winlogon = $null
try {
try {
    # --- 1. install the release
    InVM { Remove-Item C:\vcable\rel -Recurse -Force -ErrorAction SilentlyContinue; New-Item -ItemType Directory C:\vcable\rel | Out-Null }
    Copy-Item -ToSession $session -Path "$rel\*" -Destination C:\vcable\rel -Recurse -Force
    Copy-Item -ToSession $session -Path (Join-Path $root 'out\tools\echoline_test.exe') -Destination C:\vcable\echoline_test.exe -Force
    $r = InVM { $t = (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\vcable\rel\Install.ps1 -Yes 2>&1 | Out-String); [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } }
    $log.Add("> Install.ps1 -Yes (exit $($r.Rc))`n$($r.Text)")
    Check 'release installed, EcholineSvc running' ($r.Rc -in 0, 3 -and (InVM { (Get-Service EcholineSvc).Status.ToString() }) -eq 'Running')

    # --- 2. a standard user, signed in to the console
    $winlogon = InVM {
        param($u, $p)
        if (Get-LocalUser $u -ErrorAction SilentlyContinue) { Remove-LocalUser $u }
        New-LocalUser $u -Password (ConvertTo-SecureString $p -AsPlainText -Force) -PasswordNeverExpires -AccountNeverExpires | Out-Null
        Add-LocalGroupMember -Group 'Users' -Member $u -ErrorAction SilentlyContinue
        New-Item -ItemType Directory C:\vcable\std -Force | Out-Null
        icacls C:\vcable\std /grant "${u}:(OI)(CI)M" | Out-Null
        $k = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
        $saved = @{}
        foreach ($n in 'AutoAdminLogon', 'DefaultUserName', 'DefaultPassword', 'DefaultDomainName', 'AutoLogonCount') {
            $v = (Get-ItemProperty $k -Name $n -ErrorAction SilentlyContinue).$n
            $saved[$n] = $v
        }
        Set-ItemProperty $k AutoAdminLogon '1'; Set-ItemProperty $k DefaultUserName $u; Set-ItemProperty $k DefaultPassword $p
        Set-ItemProperty $k DefaultDomainName $env:COMPUTERNAME
        Remove-ItemProperty $k AutoLogonCount -ErrorAction SilentlyContinue
        # Windows 11's "only Windows Hello sign-in" (DevicePasswordLessBuildVersion 2) blocks password autologon.
        $pl = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\PasswordLess\Device'
        $saved['PasswordLess'] = (Get-ItemProperty $pl -Name DevicePasswordLessBuildVersion -ErrorAction SilentlyContinue).DevicePasswordLessBuildVersion
        if (-not (Test-Path $pl)) { New-Item $pl -Force | Out-Null }
        Set-ItemProperty $pl DevicePasswordLessBuildVersion 0 -Type DWord
        # A new account's first sign-in shows "Choose privacy settings" before the desktop.
        $oobe = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\OOBE'
        $saved['Oobe'] = (Get-ItemProperty $oobe -Name DisablePrivacyExperience -ErrorAction SilentlyContinue).DisablePrivacyExperience
        if (-not (Test-Path $oobe)) { New-Item $oobe -Force | Out-Null }
        Set-ItemProperty $oobe DisablePrivacyExperience 1 -Type DWord
        $saved
    } @($std, $stdPass)
    $isAdmin = InVM { param($u) [bool](Get-LocalGroupMember Administrators | Where-Object Name -like "*\$u") } @($std)
    Check "$std is a standard user (not in Administrators)" (-not $isAdmin)
    # Sign the standard user in (autologon).
    Restart-Guest
    $signedIn = InVM { param($u) for ($i = 0; $i -lt 90; $i++) { if (Get-Process explorer -IncludeUserName -ErrorAction SilentlyContinue | Where-Object UserName -like "*\$u") { return $true }; Start-Sleep 2 }; $false } @($std)
    Check "$std is signed in to the VM console" $signedIn
    if (-not $signedIn) { throw "$std did not sign in; stopping." }

    $r = AsStd 'whoami /groups /fo csv'
    Check 'token: INTERACTIVE, medium integrity, Administrators not enabled' ($r.Text -match 'NT AUTHORITY\\INTERACTIVE' -and $r.Text -match 'Medium Mandatory Level' -and $r.Text -notmatch 'BUILTIN\\Administrators"[^\n]*Enabled group') ''

    # --- the in-app update (-UpdateTo)
    if ($UpdateTo) {
        $fromVer = (InVM { param($e) (Get-Item $e).VersionInfo.ProductVersion } @($exe)).Split('+')[0]
        Copy-Item -ToSession $session -Path (Join-Path $PSScriptRoot 'vm\gui-update.ps1') -Destination C:\vcable\std\gui-update.ps1 -Force
        Start-StdGui
        $r = AsStd "powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\vcable\std\gui-update.ps1 -To $UpdateTo" 'Interactive' 780
        $oldPid = if ($r.Text -match 'PID=(\d+)') { [int]$Matches[1] } else { 0 }
        $handedOver = $r.Rc -eq 0 -and $r.Text -match 'APPQUIT'
        Check "app $fromVer offers $UpdateTo, the user accepts, the app hands over and quits" $handedOver ($r.Text -replace "`n", ' | ')
        if (-not $handedOver) { throw 'The in-app update did not start; stopping.' }
        $done = InVM { $f = 'C:\Program Files\Echoline\update\done.txt'; for ($i = 0; $i -lt 600 -and -not (Test-Path $f); $i++) { Start-Sleep 1 }; if (Test-Path $f) { (Get-Content $f -Raw).Trim() } else { '(no done.txt after 10 min)' } }
        $log.Add("--- update\install.log ---`n$(InVM { Get-Content 'C:\Program Files\Echoline\update\install.log' -Raw -ErrorAction SilentlyContinue })")
        Check 'the service installed the update' ($done -in 'ok', 'reboot') $done
        $new = InVM {
            param($old)
            for ($i = 0; $i -lt 60; $i++) {
                $p = Get-Process EcholineManager -IncludeUserName -ErrorAction SilentlyContinue | Where-Object Id -ne $old | Select-Object -First 1
                if ($p) { return "$($p.UserName) $((Get-Item $p.Path).VersionInfo.ProductVersion)" }
                Start-Sleep 1
            }
            'not running'
        } @($oldPid)
        Check "the app opens again as $std, version $UpdateTo" ($new -match "\\$std $([regex]::Escape($UpdateTo))") $new
        $now = InVM {
            param($e)
            $drv = (Get-PnpDevice -PresentOnly | Where-Object { $_.HardwareID -contains 'ROOT\VirtualAudioCable' } | ForEach-Object { (Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_DriverVersion).Data } | Sort-Object -Unique) -join ','
            [pscustomobject]@{ Exe = (Get-Item $e).VersionInfo.ProductVersion; Drv = $drv; Svc = (Get-Service EcholineSvc).Status.ToString(); Apps = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Echoline').DisplayVersion }
        } @($exe)
        Check "CLI, driver and Settings > Apps say $UpdateTo, EcholineSvc runs" ($now.Exe -like "$UpdateTo*" -and $now.Drv -eq "$UpdateTo.0" -and $now.Apps -eq $UpdateTo -and $now.Svc -eq 'Running') "cli $($now.Exe), driver $($now.Drv), apps $($now.Apps), service $($now.Svc)"
        WaitEndpoint 'Output (CABLE)'
        $p = Probe 'CABLE'
        Check 'CABLE loops back after the update' ($p -match 'RESULT: PASS') $p
        Stop-StdGui
    }

    # Exercise actual 64-bit COM activation from a standard interactive token.
    $activate = @'
$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitProcess) { throw 'Use x64 PowerShell' }
foreach ($i in 1..3) {
    $key = 'HKLM:\SOFTWARE\ASIO\Echoline Virtual ' + $i
    $id = [Guid](Get-ItemProperty -LiteralPath $key).CLSID
    $instance = [Activator]::CreateInstance([Type]::GetTypeFromCLSID($id, $true))
    try { Write-Output ('Virtual ' + $i + ' active') }
    finally { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($instance) }
}
$key = 'HKLM:\SOFTWARE\ASIO\Echoline Insert'
$id = [Guid](Get-ItemProperty -LiteralPath $key).CLSID
$instance = [Activator]::CreateInstance([Type]::GetTypeFromCLSID($id, $true))
try { Write-Output 'Insert active' }
finally { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($instance) }
'@
    InVM { param($script) Set-Content -LiteralPath 'C:\vcable\std\virtual.ps1' -Value $script -Encoding ASCII } @($activate)
    $r = AsStd 'powershell.exe -NoProfile -NonInteractive -File C:\vcable\std\virtual.ps1'
    Check 'standard user can load all three virtual devices and the insert device' ($r.Rc -eq 0 -and $r.Text -match 'Virtual 3 active' -and $r.Text -match 'Insert active') $r.Text

    # --- 3. the CLI as the standard user
    $r = AsStd "`"$exe`" list"
    Check 'list' ($r.Rc -eq 0 -and $r.Text -match 'CABLE') ''
    $r = AsStd "`"$exe`" add Std --rate 96000"
    WaitEndpoint 'Output (Std)'
    $p = Probe 'Std'
    Check 'add Std --rate 96000 (through the service)' ($r.Rc -in 0, 3 -and $r.Text -match "Added 'Std'" -and $p -match 'RESULT: PASS' -and $p -match '96000 Hz') "$($r.Text.Split("`n")[0]) | $p"
    $r = AsStd "`"$exe`" set Std --bits 24"
    WaitEndpoint 'Output (Std)'
    $p = Probe 'Std'
    Check 'set Std --bits 24' ($r.Rc -in 0, 3 -and $r.Text -notmatch 'warning' -and $p -match 'RESULT: PASS' -and $p -match '32-bit PCM') "$($r.Text) | $p"
    $r = AsStd "`"$exe`" rename Std StdR"
    WaitEndpoint 'Input (StdR)'
    Check 'rename Std StdR' ($r.Rc -in 0, 3 -and (Endpoints) -contains 'Input (StdR)') $r.Text
    $r = AsStd "`"$exe`" restart StdR"
    Check 'restart StdR' ($r.Rc -eq 0) $r.Text
    $r = AsStd "`"$exe`" set CABLE --rate 22050"
    Check 'a bad value is refused by the service (exit 1)' ($r.Rc -eq 1 -and $r.Text -match 'Sample rate') $r.Text
    $r = AsStd "`"$exe`" install-driver C:\x.inf"
    Check 'install-driver is refused (needs admin)' ($r.Rc -eq 1 -and $r.Text -match 'Administrator') $r.Text
    $r = AsStd "`"$exe`" remove StdR"
    Start-Sleep 1
    Check 'remove StdR' ($r.Rc -in 0, 3 -and (Endpoints) -notcontains 'Input (StdR)') $r.Text
    $ev = Events
    Check 'Event Log names the standard user' (@($ev | Where-Object { $_ -match "\\$std \(pid \d+\): \{`"verb`":`"add`"" }).Count -ge 1) (@($ev | Where-Object { $_ -match "\\$std " })[0])

    # --- 4. the same user without an interactive logon
    InVM $lsaRight @($std, $true)
    $r = AsStd "`"$exe`" add Batch" 'Batch'
    InVM $lsaRight @($std, $false)
    Check 'non-interactive (batch) logon is refused by the pipe' ($r.Rc -eq 1 -and $r.Text -match 'refused the connection' -and (Endpoints) -notcontains 'Input (Batch)') $r.Text

    # --- 5. the GUI as the standard user
    InVM { param($s) Set-Content C:\vcable\std\uia.ps1 $s -Encoding UTF8 } @($uiaScript)
    Start-StdGui
    $r = AsStd 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\vcable\std\uia.ps1' 'Interactive' 120
    $guiPid = if ($r.Text -match 'PID=(\d+)') { [int]$Matches[1] } else { 0 }
    $proc = InVM { param($id) $p = Get-Process -Id $id -IncludeUserName -ErrorAction SilentlyContinue; if ($p) { "$($p.UserName) session $($p.SessionId)" } else { 'not running' } } @($guiPid)
    $consent = InVM { [bool](Get-Process consent -ErrorAction SilentlyContinue) }
    Check 'GUI starts as the standard user with no UAC prompt' ($guiPid -gt 0 -and $proc -match "\\$std " -and -not $consent) "$proc; consent.exe running: $consent"
    Check 'GUI shows the cable' ($r.Text -match 'TITLE=Echoline' -and $r.Text -match 'HASCABLE=True') (($r.Text -split "`n" | Where-Object { $_ -match '^(TITLE|HASCABLE)' }) -join ', ')
    Start-Sleep 2
    $ev = Events
    $guiRestart = @($ev | Where-Object { $_ -match "\\$std \(pid $guiPid\): \{`"verb`":`"restart`"" -and $_ -match '"ok":true' })
    Check "GUI Restart button restarts the cable through the service" ($r.Text -match 'CLICKED' -and $guiRestart.Count -ge 1) "$(($r.Text -split "`n" | Where-Object { $_ -match '^STATUS' }) -join '') | $($guiRestart[0])"
    Stop-StdGui
}
finally {
    # --- 6. put everything back
    try {
        if (-not $session -or $session.State -ne 'Opened') { $session = Connect }
        InVM {
            param($u, $saved)
            foreach ($n in 'Std', 'StdR', 'Batch') { & 'C:\Program Files\Echoline\echoline.exe' remove $n 2>&1 | Out-Null }
            Get-ScheduledTask -TaskName 'EcholineStd*' -ErrorAction SilentlyContinue | Unregister-ScheduledTask -Confirm:$false
            Get-Process EcholineManager -ErrorAction SilentlyContinue | Stop-Process -Force
            if ($saved) {
                $k = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
                $oobe = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\OOBE'
                if ($null -eq $saved['Oobe']) { Remove-ItemProperty $oobe DisablePrivacyExperience -ErrorAction SilentlyContinue }
                else { Set-ItemProperty $oobe DisablePrivacyExperience ([int]$saved['Oobe']) -Type DWord }
                foreach ($n in @($saved.Keys | Where-Object { $_ -notin 'PasswordLess', 'Oobe' })) {
                    if ($null -eq $saved[$n]) { Remove-ItemProperty $k $n -ErrorAction SilentlyContinue } else { Set-ItemProperty $k $n $saved[$n] }
                }
                $pl = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\PasswordLess\Device'
                if ($null -eq $saved['PasswordLess']) { Remove-ItemProperty $pl DevicePasswordLessBuildVersion -ErrorAction SilentlyContinue }
                else { Set-ItemProperty $pl DevicePasswordLessBuildVersion ([int]$saved['PasswordLess']) -Type DWord }
            }
        } @($std, $winlogon)
        InVM $lsaRight @($std, $false)
        $r = InVM { $t = (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'C:\Program Files\Echoline\Uninstall.ps1' -KeepTestMode 2>&1 | Out-String); [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } }
        $log.Add("> Uninstall.ps1 -KeepTestMode (exit $($r.Rc))`n$($r.Text)")
        Check 'Uninstall.ps1 -KeepTestMode' ($r.Rc -in 0, 3) (($r.Text -split "`n" | Where-Object { $_ -match 'Removed|uninstalled|rror|failed' }) -join ' | ')
        # Sign the standard user out (and back to the saved autologon) before deleting it.
        Restart-Guest
        InVM {
            param($u)
            Remove-LocalUser $u -ErrorAction SilentlyContinue
            Get-CimInstance Win32_UserProfile | Where-Object { $_.LocalPath -like "*\$u" } | Remove-CimInstance -ErrorAction SilentlyContinue
            Remove-Item C:\vcable\std -Recurse -Force -ErrorAction SilentlyContinue
        } @($std)
        Remove-PSSession $session -ErrorAction SilentlyContinue
    } catch { Write-Host "Cleanup problem: $($_.Exception.Message)" -ForegroundColor Yellow; $log.Add("cleanup: $_") }
    Restore-TestSetup
}
} catch { Check 'test ran to the end' $false $_.Exception.Message }

$log -join "`n" | Set-Content (Join-Path $root 'out\vm\last-standarduser-report.txt')
if ($fails) { Write-Host "`nSTANDARD USER RESULT: FAIL ($fails check(s)) - see out\vm\last-standarduser-report.txt" -ForegroundColor Red; exit 1 }
Write-Host "`nSTANDARD USER RESULT: PASS" -ForegroundColor Green
