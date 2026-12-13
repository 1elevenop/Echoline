# HOST script (elevated PowerShell on YOUR PC). M9 step 1 spike: can a LocalSystem service do
# the cable work, and can a standard user set Windows' endpoint device format (IPolicyConfig)?
#   - runs echoline add/set/rename/restart/remove as SYSTEM (scheduled task, session 0) and checks
#     the endpoints, Windows' device format and a loopback after each;
#   - creates a temporary standard user, checks that it cannot change a cable through the CLI,
#     then makes Windows' cached device format stale and lets that user fix it with
#     echoline_test --sync-format (the same IPolicyConfig call as EndpointFormat.Sync).
# Starts and ends with one cable; deletes the temporary user. Report: out\vm\last-service-spike.txt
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
$stdUser = 'EchoStd'
# Throwaway password for the temporary VM-only account; it is deleted at the end.
$stdPass = -join ((48..57) + (65..90) + (97..122) | Get-Random -Count 20 | ForEach-Object { [char]$_ }) + '!a1'

function Check([string]$what, [bool]$ok, [string]$detail = '') {
    $script:fails += [int](-not $ok)
    Write-Host ("  {0}  {1}  {2}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $what, $detail) -ForegroundColor $(if ($ok) { 'Green' } else { 'Red' })
    $log.Add("[$(if ($ok) { 'PASS' } else { 'FAIL' })] $what $detail")
}

# Runs one command line in the VM as SYSTEM ($as = 'SYSTEM') or as the standard user, through a
# one-shot scheduled task. Returns exit code and output.
function AsTask([string]$as, [string]$cmdline) {
    $r = Invoke-Command -Session $session -ArgumentList $as, $cmdline, $stdUser, $stdPass {
        param($as, $cmdline, $stdUser, $stdPass)
        $dir = 'C:\vcable\spike'
        $out = "$dir\out.txt"
        Remove-Item $out -ErrorAction SilentlyContinue
        Set-Content "$dir\run.cmd" "@echo off`r`n$cmdline > `"$out`" 2>&1`r`n>> `"$out`" echo EXIT=%errorlevel%" -Encoding Ascii
        $act = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument "/c `"$dir\run.cmd`""
        $name = 'EcholineSpike'
        if ($as -eq 'SYSTEM') {
            $prn = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
            Register-ScheduledTask -TaskName $name -Action $act -Principal $prn -Force | Out-Null
        } else {
            Register-ScheduledTask -TaskName $name -Action $act -User $stdUser -Password $stdPass -RunLevel Limited -Force | Out-Null
        }
        Start-ScheduledTask -TaskName $name
        # Wait for run.cmd's last line (the task can sit queued for a moment before it starts).
        for ($i = 0; $i -lt 180 -and -not ((Test-Path $out) -and (Select-String -Path $out -Pattern '^EXIT=' -Quiet)); $i++) { Start-Sleep 1 }
        $info = Get-ScheduledTaskInfo -TaskName $name
        Unregister-ScheduledTask -TaskName $name -Confirm:$false
        $t = if (Test-Path $out) { (Get-Content $out) -join "`n" } else { "(no output; task result $($info.LastTaskResult))" }
        $rc = if ($t -match 'EXIT=(-?\d+)') { [int]$Matches[1] } else { -1 }
        [pscustomobject]@{ Rc = $rc; Text = ($t -replace '(?m)^EXIT=-?\d+\s*$', '').Trim() }
    }
    $log.Add("> [$as] $cmdline  (exit $($r.Rc))`n$($r.Text)")
    $r
}
function Admin([string[]]$a) {
    Invoke-Command -Session $session -ArgumentList (,$a) { param($a) $t = (& C:\vcable\echoline.exe @a 2>&1 | ForEach-Object { "$_" }) -join "`n"; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } }
}
function Endpoints { Invoke-Command -Session $session { @(Get-PnpDevice -Class AudioEndpoint -PresentOnly | Where-Object Status -eq 'OK' | ForEach-Object FriendlyName) } }
function WaitEndpoint([string]$want) { for ($i = 0; $i -lt 20; $i++) { if ((Endpoints) -contains $want) { return }; Start-Sleep 1 } }
function CableId([string]$name) { (Admin 'list').Text -split "`n" | Where-Object { $_ -match "^$name\s" } | ForEach-Object { ($_.Trim() -split '\s+')[-1] } | Select-Object -First 1 }
# Exclusive loopback run as the admin session: Windows' device formats (both sides) and the result.
function Probe([string]$id) {
    $t = Invoke-Command -Session $session -ArgumentList $id { param($d) & C:\vcable\echoline_test.exe --seconds 3 --exclusive --device $d 2>&1 | Out-String }
    $log.Add("> [admin] echoline_test --exclusive --device $id`n$t")
    [pscustomobject]@{
        Formats = @($t -split "`n" | Where-Object { $_ -match '(Playback|Recording) device format' } | ForEach-Object { ($_ -replace '^.*:\s*', '').Trim() })
        Result  = ($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join ''
    }
}
# Grants ($grant) or removes SeBatchLogonRight for one local account (LsaAdd/RemoveAccountRights).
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
        uint s = LsaOpenPolicy(IntPtr.Zero, ref oa, 0x811, out h);   // POLICY_CREATE_ACCOUNT | LOOKUP_NAMES | VIEW_LOCAL
        if (s != 0) return LsaNtStatusToWinError(s);
        var us = new US { Len = (ushort)(right.Length * 2), Max = (ushort)(right.Length * 2 + 2), Buf = Marshal.StringToHGlobalUni(right) };
        try { s = grant ? LsaAddAccountRights(h, sid, new[] { us }, 1) : LsaRemoveAccountRights(h, sid, false, new[] { us }, 1); }
        finally { Marshal.FreeHGlobal(us.Buf); LsaClose(h); }
        return LsaNtStatusToWinError(s);
    }
}
'@
    }
    $sid = (Get-LocalUser $u).SID
    $b = New-Object byte[] $sid.BinaryLength; $sid.GetBinaryForm($b, 0)
    $rc = [EchoLsa]::Set($b, 'SeBatchLogonRight', $grant)
    if ($rc -ne 0 -and $grant) { throw "LsaAddAccountRights failed ($rc)" }
}
function FormatsAre($p, [string]$prefix) { $p.Formats.Count -eq 2 -and @($p.Formats | Where-Object { -not $_.StartsWith($prefix) }).Count -eq 0 }

try {
    Copy-Item -ToSession $session -Path (Join-Path $root 'out\tools\echoline.exe') -Destination C:\vcable\echoline.exe -Force
    Copy-Item -ToSession $session -Path (Join-Path $root 'out\tools\echoline_test.exe') -Destination C:\vcable\echoline_test.exe -Force
    Invoke-Command -Session $session -ArgumentList $stdUser, $stdPass {
        param($u, $p)
        if (Get-LocalUser $u -ErrorAction SilentlyContinue) { Remove-LocalUser $u }
        New-LocalUser $u -Password (ConvertTo-SecureString $p -AsPlainText -Force) -PasswordNeverExpires -AccountNeverExpires | Out-Null
        Add-LocalGroupMember -Group 'Users' -Member $u -ErrorAction SilentlyContinue
        New-Item -ItemType Directory C:\vcable\spike -Force | Out-Null
        icacls C:\vcable\spike /grant "${u}:(OI)(CI)M" | Out-Null
    }
    # The VM's policy gives standard users no batch logon right, so a task as this user never
    # starts (and Start-Process -Credential fails from a remote session). Grant the right to this
    # one account only; the cleanup takes it away again before deleting the account.
    Invoke-Command -Session $session -ArgumentList $stdUser, $true $lsaRight
    $isAdmin = Invoke-Command -Session $session -ArgumentList $stdUser { param($u) [bool](Get-LocalGroupMember Administrators | Where-Object Name -like "*\$u") }
    Check "temporary user $stdUser is a standard user" (-not $isAdmin)

    # --- As SYSTEM (what the service would be) -------------------------------------------------
    $r = AsTask 'SYSTEM' 'C:\vcable\echoline.exe add Spike --rate 96000 --bits 24 --ch 6'
    WaitEndpoint 'Output (Spike)'
    $id = CableId 'Spike'
    $p = Probe $id
    Check 'SYSTEM: add Spike (96 kHz / 24 / 6 ch)' ($r.Rc -in 0, 3 -and $r.Text -notmatch 'warning' -and $id) $r.Text
    Check 'SYSTEM: add synced the Windows device format' (FormatsAre $p '96000 Hz, 32-bit PCM, 6 ch') ($p.Formats -join ' / ')
    Check 'SYSTEM: Spike loops back' ($p.Result -match 'PASS') $p.Result

    $r = AsTask 'SYSTEM' 'C:\vcable\echoline.exe set Spike --rate 44100 --bits 16 --ch 2'
    WaitEndpoint 'Output (Spike)'
    $p = Probe $id
    Check 'SYSTEM: set 44.1 kHz / 16 / 2 ch' ($r.Rc -in 0, 3 -and $r.Text -notmatch 'warning') $r.Text
    Check 'SYSTEM: set synced the Windows device format' (FormatsAre $p '44100 Hz, 16-bit') ($p.Formats -join ' / ')

    $r = AsTask 'SYSTEM' 'C:\vcable\echoline.exe rename Spike SpikeR'
    WaitEndpoint 'Input (SpikeR)'
    $ep = Endpoints
    Check 'SYSTEM: rename Spike -> SpikeR' ($r.Rc -in 0, 3 -and $ep -contains 'Input (SpikeR)' -and $ep -contains 'Output (SpikeR)') "endpoints: $($ep -join ', ')"

    $r = AsTask 'SYSTEM' 'C:\vcable\echoline.exe restart SpikeR'
    WaitEndpoint 'Output (SpikeR)'
    $p = Probe $id
    Check 'SYSTEM: restart, then loopback' ($r.Rc -eq 0 -and $p.Result -match 'PASS') "$($r.Text) $($p.Result)"

    # --- As a standard user ----------------------------------------------------------------------
    $r = AsTask $stdUser 'C:\vcable\echoline.exe list'
    Check 'standard user: list works' ($r.Rc -eq 0 -and $r.Text -match 'SpikeR') ''
    $r = AsTask $stdUser 'C:\vcable\echoline.exe set SpikeR --safety 10'
    Check 'standard user: set is refused today (the gap M9 closes)' ($r.Rc -ne 0) $r.Text

    # Make Windows' cached device format stale: the cable becomes 48 kHz, Windows still says 44.1.
    $r = AsTask 'SYSTEM' "reg add `"HKLM\SYSTEM\CurrentControlSet\Enum\$id\Device Parameters`" /v SampleRate /t REG_DWORD /d 48000 /f && C:\vcable\echoline.exe restart SpikeR"
    WaitEndpoint 'Output (SpikeR)'
    $p = Probe $id
    Check 'setup: device format is stale (44.1 kHz on a 48 kHz cable)' ($r.Rc -eq 0 -and (FormatsAre $p '44100 Hz')) "$($r.Text) | $($p.Formats -join ' / ')"

    $r = AsTask $stdUser "C:\vcable\echoline_test.exe --seconds 1 --sync-format --device $id"
    $p = Probe $id
    Check 'standard user: IPolicyConfig SetDeviceFormat' ($r.Text -match 'set to the cable format: done') (($r.Text -split "`n" | Where-Object { $_ -match 'format|FAIL|0x' }) -join ' | ')
    Check 'standard user: Windows device format is now 48 kHz' (FormatsAre $p '48000 Hz, 16-bit') ($p.Formats -join ' / ')

    $r = AsTask 'SYSTEM' 'C:\vcable\echoline.exe remove SpikeR'
    $ep = Endpoints
    Check 'SYSTEM: remove SpikeR' ($r.Rc -in 0, 3 -and $ep -notcontains 'Input (SpikeR)') "endpoints: $($ep -join ', ')"

    $lb = Invoke-Command -Session $session { $t = & C:\vcable\echoline_test.exe --seconds 3 --exclusive 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join '' }
    Check 'the first cable still works' ($lb -match 'PASS') $lb
}
finally {
    try { Invoke-Command -Session $session -ArgumentList $stdUser, $false $lsaRight } catch { }
    try {
        Invoke-Command -Session $session -ArgumentList $stdUser {
            param($u)
            foreach ($n in 'Spike', 'SpikeR') { & C:\vcable\echoline.exe remove $n 2>&1 | Out-Null }
            Unregister-ScheduledTask -TaskName 'EcholineSpike' -Confirm:$false -ErrorAction SilentlyContinue
            Remove-LocalUser $u -ErrorAction SilentlyContinue
            Get-CimInstance Win32_UserProfile | Where-Object { $_.LocalPath -like "*\$u" } | Remove-CimInstance -ErrorAction SilentlyContinue
            Remove-Item C:\vcable\spike -Recurse -Force -ErrorAction SilentlyContinue
        }
    } catch { }
    Remove-PSSession $session -ErrorAction SilentlyContinue
}
$log -join "`n" | Set-Content (Join-Path $root 'out\vm\last-service-spike.txt')
if ($fails) { Write-Host "`nSPIKE RESULT: FAIL ($fails check(s)) - see out\vm\last-service-spike.txt" -ForegroundColor Red; exit 1 }
Write-Host "`nSPIKE RESULT: PASS" -ForegroundColor Green
