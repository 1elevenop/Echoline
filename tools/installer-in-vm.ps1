# HOST script (elevated PowerShell on YOUR PC). M9 step 8 check of the real installer in the VM:
#   1. builds a test release into out\m9-release (never over out\Echoline-<version>), copies it in;
#   2. Install.ps1 -Yes: EcholineSvc registered (auto start, LocalSystem, restart on failure,
#      quoted path), running, answers on the pipe, the CLI works through it, the cable loops back;
#   3. repair: service set to manual and stopped, Install.ps1 again puts it back;
#   4. the service's update path without GitHub: the real run-update.ps1 (ServiceUpdater.RunScript)
#      runs Install.ps1 -Unattended as SYSTEM from the admin-only update folder while the service
#      runs; done.txt says ok, the service runs again, the cable still works;
#      The mixer engine runs during this update and is replaced;
#   5. Uninstall.ps1 -KeepTestMode removes the service, the app, a running engine and the cables;
#   6. puts the VM back to its usual test state (install-in-vm.ps1 -Configuration Release).
# Report: out\vm\last-installer-report.txt
#Requires -RunAsAdministrator
param([string]$VMName = 'VCable-Test', [switch]$NoBuild)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
$rel = Join-Path $root 'out\m9-release'
if (-not $NoBuild) { & (Join-Path $PSScriptRoot 'make-release.ps1') -OutDir $rel }
if (-not (Test-Path "$rel\Install.ps1")) { throw "No release in $rel" }

# The service's real update script, from the built Echoline.Core.
$coreDll = Get-ChildItem (Join-Path $root 'manager\Echoline.Core\bin') -Recurse -Filter Echoline.Core.dll | Sort-Object LastWriteTime | Select-Object -Last 1
Add-Type -Path $coreDll.FullName
$updRoot = 'C:\Program Files\Echoline\update'
$updDir = Join-Path $updRoot '9.9.9'
$runScript = [Echoline.Core.Service.ServiceUpdater]::RunScript($updRoot, $updDir)

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))
$session = New-PSSession -VMName $VMName -Credential $cred
$log = New-Object System.Collections.Generic.List[string]
$fails = 0
$exe = 'C:\Program Files\Echoline\echoline.exe'

function Check([string]$what, [bool]$ok, [string]$detail = '') {
    $script:fails += [int](-not $ok)
    Write-Host ("  {0}  {1}  {2}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $what, $detail) -ForegroundColor $(if ($ok) { 'Green' } else { 'Red' })
    $log.Add("[$(if ($ok) { 'PASS' } else { 'FAIL' })] $what $detail")
}
function InVM([scriptblock]$sb, [object[]]$argList = @()) { Invoke-Command -Session $session -ScriptBlock $sb -ArgumentList $argList }
function RunInstaller([string]$script, [string[]]$a) {
    $r = InVM { param($s, $a) $t = (& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $s @a 2>&1 | ForEach-Object { "$_" }) -join "`n"; [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } } @($script, $a)
    $log.Add("> $script $($a -join ' ')  (exit $($r.Rc))`n$($r.Text)")
    $r
}
function ServiceInfo {
    InVM {
        $c = Get-CimInstance Win32_Service -Filter "Name='EcholineSvc'"
        if (-not $c) { return $null }
        [pscustomobject]@{ State = $c.State; Start = $c.StartMode; Path = $c.PathName; Account = $c.StartName; Failure = (sc.exe qfailure EcholineSvc | Out-String) }
    }
}
function PipeVersion {
    InVM {
        $p = New-Object System.IO.Pipes.NamedPipeClientStream('.', 'Echoline', 'InOut', 'None', 'Identification')
        try { $p.Connect(5000); $w = New-Object System.IO.StreamWriter($p); $w.WriteLine('{"verb":"version"}'); $w.Flush(); (New-Object System.IO.StreamReader($p)).ReadLine() }
        catch { "error: $($_.Exception.Message)" } finally { $p.Dispose() }
    }
}
function Loopback { InVM { $t = & C:\vcable\echoline_test.exe --seconds 3 --exclusive 2>&1 | Out-String; ($t -split "`n" | Where-Object { $_ -match 'RESULT' }) -join '' } }
function DriverServiceOk { InVM { (sc.exe qc Echoline | Out-String) -match 'KERNEL_DRIVER' } }
# Check the 64-bit registry view and signer in the guest. Keep a real DLL mapping
# in the remote PowerShell process through repair, update and uninstall.
function CheckVirtual([string]$phase, [bool]$installed = $true) {
    $result = InVM {
        param($want)
        foreach ($i in 0..3) {
            $clsid = '{87EC120' + $i + '-953B-4C12-B250-380FC429A315}'
            $name = if ($i -eq 3) { 'Echoline Insert' } else { "Echoline Virtual $($i + 1)" }
            $key = "HKLM:\SOFTWARE\ASIO\$name"
            $server = "HKLM:\SOFTWARE\Classes\CLSID\$clsid\InprocServer32"
            if (-not $want) {
                if ((Test-Path -LiteralPath $key) -or (Test-Path -LiteralPath $server)) { throw "Stale ASIO class $clsid" }
                continue
            }
            if ((Get-ItemProperty -LiteralPath $key).CLSID -ne $clsid) { throw "Wrong CLSID for $key" }
            $dll = (Get-Item -LiteralPath $server).GetValue('')
            $sign = Get-AuthenticodeSignature -LiteralPath $dll
            if ($sign.Status -ne 'Valid' -or $sign.SignerCertificate.Thumbprint -ne
                (Get-AuthenticodeSignature "$env:ProgramFiles\Echoline\EcholineManager.exe").SignerCertificate.Thumbprint) {
                throw "Incorrect signature on $dll"
            }
            if ($i -eq 0 -and -not $global:EcholineTestLibrary) {
                Add-Type -Name Library -Namespace EcholineTest -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
public static extern System.IntPtr LoadLibraryW(string path);
[System.Runtime.InteropServices.DllImport("kernel32.dll")]
public static extern bool FreeLibrary(System.IntPtr library);
'@
                $global:EcholineTestLibrary = [EcholineTest.Library]::LoadLibraryW($dll)
                if ($global:EcholineTestLibrary -eq [IntPtr]::Zero) { throw "LoadLibrary failed for $dll" }
            }
        }
        if (-not $want -and $global:EcholineTestLibrary) {
            if (-not [EcholineTest.Library]::FreeLibrary($global:EcholineTestLibrary)) { throw 'FreeLibrary failed' }
            $global:EcholineTestLibrary = $null
            $dir = "$env:ProgramFiles\Echoline"
            Get-ChildItem -LiteralPath $dir -Filter 'echoline-asio-*.dll' -File -ErrorAction SilentlyContinue |
                Remove-Item -Force
            if ((Test-Path -LiteralPath $dir) -and -not (Get-ChildItem -LiteralPath $dir -Force)) {
                Remove-Item -LiteralPath $dir -Force
            }
        }
        'ok'
    } @($installed)
    Check "Virtual ASIO $phase" ($result -eq 'ok') "$result"
}
function CheckService([string]$when) {
    $s = ServiceInfo
    Check "$when`: EcholineSvc running, automatic, LocalSystem" ($s -and $s.State -eq 'Running' -and $s.Start -eq 'Auto' -and $s.Account -eq 'LocalSystem') "$($s.State) / $($s.Start) / $($s.Account)"
    Check "$when`: service path is quoted" ($s.Path -eq "`"$exe`" service") $s.Path
    Check "$when`: restarts on failure" ($s.Failure -match 'RESTART') (($s.Failure -split "`n" | Where-Object { $_ -match 'RESTART' } | Select-Object -First 1) -as [string]).Trim()
    $v = PipeVersion
    Check "$when`: answers on the pipe" ($v -match '"ok":true' -and $v -match '"protocolVersion":1') $v
}

# Starts the installed mixer engine, as a user's app would. Returns its process ID.
function StartEngine {
    InVM {
        $p = Start-Process 'C:\Program Files\Echoline\echoline-engine.exe' -ArgumentList '--name', 'insttest', '--data', 'C:\vcable\engine-data' -PassThru -WindowStyle Hidden
        Start-Sleep 3
        if ($p.HasExited) { 0 } else { $p.Id }
    }
}
function EngineAlive([int]$id) { InVM { param($i) [bool](Get-Process -Id $i -ErrorAction SilentlyContinue | Where-Object Name -eq 'echoline-engine') } @($id) }

try {
    Check 'VM starts with the driver service intact and no EcholineSvc' ((DriverServiceOk) -and -not (ServiceInfo))
    InVM { Remove-Item C:\vcable\rel -Recurse -Force -ErrorAction SilentlyContinue; New-Item -ItemType Directory C:\vcable\rel | Out-Null }
    Copy-Item -ToSession $session -Path "$rel\*" -Destination C:\vcable\rel -Recurse -Force

    # --- 2. install
    $r = RunInstaller 'C:\vcable\rel\Install.ps1' @('-Yes')
    Check 'Install.ps1 -Yes' ($r.Rc -in 0, 3) (($r.Text -split "`n" | Where-Object { $_ -match 'EcholineSvc is|error|fail' }) -join ' | ')
    CheckService 'after install'
    CheckVirtual 'after install'
    $cli = InVM { param($e) $t = (& $e list --via-service 2>&1 | Out-String); [pscustomobject]@{ Rc = $LASTEXITCODE; Text = $t } } @($exe)
    Check 'installed CLI lists cables through the service' ($cli.Rc -eq 0 -and $cli.Text -match 'Running') ($cli.Text -split "`n" | Select-Object -Skip 1 -First 1)
    $lb = Loopback
    Check 'the cable loops back on the release driver' ($lb -match 'PASS') $lb
    Check 'driver service is still the kernel driver' (DriverServiceOk)

    # --- 3. repair
    InVM { Stop-Service EcholineSvc -Force; Set-Service EcholineSvc -StartupType Manual }
    $r = RunInstaller 'C:\vcable\rel\Install.ps1' @('-Yes')
    Check 'Install.ps1 again (repair)' ($r.Rc -in 0, 3) ''
    CheckService 'after repair'
    CheckVirtual 'after repair'

    # --- 4. the service's unattended update path, as SYSTEM, while the service and the mixer engine run
    $engine = StartEngine
    Check 'the installed mixer engine starts' ($engine -ne 0) "process $engine"
    InVM {
        param($dir, $root, $script)
        Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue
        New-Item -ItemType Directory $dir -Force | Out-Null
        Copy-Item C:\vcable\rel\* $dir -Recurse -Force
        Remove-Item (Join-Path $root 'done.txt'), (Join-Path $root 'install.log') -ErrorAction SilentlyContinue
        Set-Content (Join-Path $dir 'run-update.ps1') $script -Encoding UTF8
        $ps = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
        $act = New-ScheduledTaskAction -Execute $ps -Argument "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$dir\run-update.ps1`"" -WorkingDirectory 'C:\Program Files\Echoline'
        $prn = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
        Register-ScheduledTask -TaskName 'EcholineUpdateTest' -Action $act -Principal $prn -Force | Out-Null
        Start-ScheduledTask 'EcholineUpdateTest'
    } @($updDir, $updRoot, $runScript)
    $done = InVM { param($root) $f = Join-Path $root 'done.txt'; for ($i = 0; $i -lt 300 -and -not (Test-Path $f); $i++) { Start-Sleep 1 }; if (Test-Path $f) { (Get-Content $f -Raw).Trim() } else { '(no done.txt after 5 min)' } } @($updRoot)
    $ulog = InVM { param($root) Get-Content (Join-Path $root 'install.log') -Raw -ErrorAction SilentlyContinue; Unregister-ScheduledTask 'EcholineUpdateTest' -Confirm:$false -ErrorAction SilentlyContinue } @($updRoot)
    $log.Add("--- unattended install.log ---`n$ulog")
    Check 'unattended install as SYSTEM: done.txt' ($done -in 'ok', 'reboot') $done
    Check 'unattended install stopped and restarted the service' ($ulog -match 'Registering the Echoline service' -and $ulog -match 'EcholineSvc is Running') ''
    CheckService 'after the unattended update'
    CheckVirtual 'after the unattended update'
    $lb = Loopback
    Check 'the cable still works after the update' ($lb -match 'PASS') $lb

    Check 'the update stopped the running engine and installed the new one' ($engine -ne 0 -and -not (EngineAlive $engine) -and
        (InVM { (Get-FileHash 'C:\Program Files\Echoline\echoline-engine.exe').Hash }) -eq (Get-FileHash "$rel\echoline-engine.exe").Hash)

    # --- 5. uninstall
    $engine = StartEngine
    $r = RunInstaller 'C:\Program Files\Echoline\Uninstall.ps1' @('-KeepTestMode')
    CheckVirtual 'after uninstall' $false
    Check 'Uninstall.ps1 -KeepTestMode' ($r.Rc -in 0, 3) (($r.Text -split "`n" | Where-Object { $_ -match 'Removed|uninstalled' }) -join ' | ')
    $after = InVM { [pscustomobject]@{ Svc = [bool](Get-Service EcholineSvc -ErrorAction SilentlyContinue); Dir = (Test-Path 'C:\Program Files\Echoline'); Cables = @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'ROOT\VirtualAudioCable' }).Count; Tsg = ((bcdedit /enum '{current}' | Out-String) -match 'testsigning\s+Yes') } }
    Check 'uninstall removed the service, the folder and the cables; test mode kept' (-not $after.Svc -and -not $after.Dir -and $after.Cables -eq 0 -and $after.Tsg) "service $($after.Svc), folder $($after.Dir), cables $($after.Cables), testsigning $($after.Tsg)"
    Check 'uninstall stopped the running engine' ($engine -ne 0 -and -not (EngineAlive $engine))
    InVM { Remove-Item C:\vcable\engine-data -Recurse -Force -ErrorAction SilentlyContinue }
}
finally {
    Remove-PSSession $session -ErrorAction SilentlyContinue
}

# --- 6. back to the usual test state: one cable from the VM bundle, no installed app
Write-Host "`nRestoring the VM's test setup..."
$restore = & (Join-Path $PSScriptRoot 'install-in-vm.ps1') -VMName $VMName -Configuration Release 2>&1 | Out-String
$log.Add("--- restore ---`n$restore")
$session = New-PSSession -VMName $VMName -Credential $cred
try {
    $lb = Loopback
    Check 'VM restored: one cable, loops back' ($lb -match 'PASS') $lb
} finally { Remove-PSSession $session -ErrorAction SilentlyContinue }

$log -join "`n" | Set-Content (Join-Path $root 'out\vm\last-installer-report.txt')
if ($fails) { Write-Host "`nINSTALLER RESULT: FAIL ($fails check(s)) - see out\vm\last-installer-report.txt" -ForegroundColor Red; exit 1 }
Write-Host "`nINSTALLER RESULT: PASS" -ForegroundColor Green
