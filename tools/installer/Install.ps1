# Echoline installer (test-signed build). Double-click Install.cmd, or from an elevated PowerShell:
#   powershell -ExecutionPolicy Bypass -File .\Install.ps1 [-CableName Echoline] [-Yes]
# 1. If test mode is off, it explains it and, only after you agree, turns it on and finishes the
#    install by itself after the restart. If Secure Boot is on, it says how to turn it off first.
# 2. Installs the driver and the Echoline app to "C:\Program Files\Echoline", adds one cable if
#    none exists, registers the Echoline service (EcholineSvc: lets signed-in users change cables
#    and install updates without admin rights) and an uninstaller in Settings > Apps. Safe to run
#    again (repair/update).
# -Yes answers yes to "turn test mode on?" (for scripted installs); it never restarts the PC itself.
# -StartApp opens the Echoline app when done (an elevated app's updater runs the installer this way).
# -Unattended: run by the Echoline service for an update (M9). Never asks, never changes test mode
#   (it stops if test mode is off) and never opens the app (the app waits for the result itself).
#Requires -RunAsAdministrator
param([string]$CableName = 'Echoline', [switch]$Yes, [switch]$Resume, [switch]$StartApp, [switch]$Unattended)
$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitProcess) { throw 'Install with 64-bit PowerShell.' }
$src = $PSScriptRoot
$dest = Join-Path $env:ProgramFiles 'Echoline'
$arpKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Echoline'
$resumeTask = 'Echoline - finish install'
$version = (Get-Content (Join-Path $src 'VERSION.txt') -TotalCount 1).Trim()

function Step([string]$t) { Write-Host "`n== $t" -ForegroundColor Cyan }
function Ask([string]$q) {
    if ($Unattended) { throw "The unattended update cannot answer: $q" }
    if ($Yes) { Write-Host "$q yes (-Yes)"; return $true }
    do { $a = (Read-Host "$q [Y/N]").Trim().ToUpperInvariant() } while ($a -notin 'Y', 'N', 'YES', 'NO')
    return $a.StartsWith('Y')
}
# Test mode in the running Windows (the boot options it started with), and as set for the next start.
function TestModeOn { (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control').SystemStartOptions -match '\bTESTSIGNING\b' }
function TestModeNextBoot { (bcdedit /enum '{current}' | Out-String) -match 'testsigning\s+Yes' }

if ($Resume) { Unregister-ScheduledTask -TaskName $resumeTask -Confirm:$false -ErrorAction SilentlyContinue }

# 0. Can this PC run Echoline at all? (The driver is built for 64-bit Intel/AMD Windows 11.)
Step 'Checking this PC'
$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
$build = [int](Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion').CurrentBuildNumber
if ($arch -ne 'AMD64') {
    Write-Host "This PC has an $arch processor. Echoline currently runs only on 64-bit Intel or AMD PCs." -ForegroundColor Yellow
    exit 1
}
if ($build -lt 22000) {
    Write-Host "This PC runs Windows build $build. Echoline needs Windows 11 (build 22000 or newer)." -ForegroundColor Yellow
    exit 1
}
Write-Host "Windows build $build, ${arch}: OK."

# Anti-cheat drivers that refuse to run with Secure Boot off or test mode on.
$antiCheat = [ordered]@{
    vgk = 'Riot Vanguard (Valorant, League of Legends)'; EasyAntiCheat = 'Easy Anti-Cheat'; EasyAntiCheat_EOS = 'Easy Anti-Cheat'
    BEService = 'BattlEye'; FACEIT = 'FACEIT'; ESEADriver2 = 'ESEA'
}
$found = @($antiCheat.Keys | Where-Object { Get-Service $_ -ErrorAction SilentlyContinue } | ForEach-Object { $antiCheat[$_] } | Select-Object -Unique)

# 1. The driver is test-signed: Windows loads it only in test mode.
Step 'Checking test mode'
if ($Unattended -and -not (TestModeOn)) { throw 'Test mode is off, so the update stopped. Run Install.cmd from the release to turn it on.' }
if (-not (TestModeOn)) {
    if ($found) {
        Write-Host @"
This PC has game anti-cheat software: $($found -join ', ').
Some of it refuses to run while test mode is on or Secure Boot is off (Riot Vanguard needs
Secure Boot on Windows 11). Those games will not start until you uninstall Echoline, turn test
mode off and turn Secure Boot back on. A Microsoft-signed Echoline would not have this problem.
"@ -ForegroundColor Yellow
        if (-not (Ask 'Continue anyway?')) { Write-Host 'Nothing was changed.'; exit 1 }
    }
    $secureBoot = $false
    try { $secureBoot = Confirm-SecureBootUEFI } catch { }
    if ($secureBoot) {
        Write-Host @"
Secure Boot is ON. Windows does not allow test mode while it is on, so it has to be turned
off first in your PC's firmware (UEFI/BIOS) setup:
  1. Restart into the firmware setup (this installer can do it for you, below).
  2. Find "Secure Boot" (often under Boot or Security), set it to Disabled, save and exit.
  3. When Windows is back, run Install.cmd again.
"@
        if (-not $Yes -and (Ask 'Restart into the firmware setup now?')) { shutdown /r /fw /t 5 }
        exit 1
    }
    Write-Host @"
Echoline's driver is not yet signed by Microsoft, so Windows only loads it in "test mode".
Test mode:
  - shows a small "Test Mode" watermark on the desktop,
  - lets Windows load drivers that Microsoft has not signed, which is less protection,
  - can make some anti-cheat games or banking apps refuse to run.
You can turn it off again at any time (the uninstaller offers to).
"@
    if (TestModeNextBoot) { Write-Host 'Test mode is already set to turn on at the next restart.' }
    elseif (-not (Ask 'Turn test mode on?')) { Write-Host 'Nothing was changed.'; exit 1 }

    # BitLocker measures boot settings: pause it for one restart so it does not ask for the recovery key.
    $bl = $null; try { $bl = Get-BitLockerVolume -MountPoint $env:SystemDrive -ErrorAction Stop } catch { }   # no BitLocker module/CIM: nothing to pause
    if ($bl -and $bl.ProtectionStatus -eq 'On') {
        Suspend-BitLocker -MountPoint $env:SystemDrive -RebootCount 1 | Out-Null
        Write-Host 'BitLocker is paused for the next restart only (so it does not ask for the recovery key).'
    }
    $o = bcdedit /set testsigning on 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { throw "Could not turn test mode on: $o" }

    # Finish the install by itself at the next sign-in, from a copy that survives the restart.
    # Stage under Program Files: standard users can create folders in ProgramData, so a copy
    # there could be swapped before the elevated logon task runs it.
    $stage = Join-Path $env:ProgramFiles 'Echoline\setup'
    if ($src -ne $stage) {
        if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
        New-Item -ItemType Directory -Force $stage | Out-Null
        Copy-Item "$src\*" $stage -Recurse -Force
    }
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    $act = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -File `"$stage\Install.ps1`" -Resume -CableName `"$CableName`""
    $trg = New-ScheduledTaskTrigger -AtLogOn -User $me
    $prn = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive -RunLevel Highest
    Register-ScheduledTask -TaskName $resumeTask -Action $act -Trigger $trg -Principal $prn -Force | Out-Null

    Write-Host "`nTest mode is on. Windows must restart; the install finishes by itself after you sign in." -ForegroundColor Green
    if (-not $Yes -and (Ask 'Restart now?')) { Restart-Computer -Force }
    exit 2
}
Write-Host 'Test mode is on.'

# 2. Trust the test certificate that signed the driver (Root + TrustedPublisher).
Step 'Trusting the Echoline test certificate'
$cer = Join-Path $src 'echoline-test.cer'
$thumb = (New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 $cer).Thumbprint
$addedStores = @()
if (Test-Path $arpKey) { $addedStores = @((Get-ItemProperty $arpKey).CertStoresAdded -split ',' | Where-Object { $_ }) }
foreach ($store in 'Root', 'TrustedPublisher') {
    if (-not (Test-Path "Cert:\LocalMachine\$store\$thumb")) {
        # certutil: Import-Certificate can fail with E_ACCESSDENIED on the machine Root store.
        $out = certutil -addstore -f $store $cer 2>&1 | Out-String
        if ($LASTEXITCODE -ne 0) { throw "certutil -addstore $store failed (exit $LASTEXITCODE):`n$out" }
        if ($addedStores -notcontains $store) { $addedStores += $store }
    }
}
Write-Host "Certificate $thumb trusted."

# 3. Copy the app.
Step "Copying files to $dest"
# The app and the mixer engine: Windows cannot replace a running file. The app starts the engine again.
$running = @(Get-Process EcholineManager, echoline-engine -ErrorAction SilentlyContinue)
$running | Stop-Process -Force
$running | Wait-Process -Timeout 15 -ErrorAction SilentlyContinue
# The Echoline service (M9) runs echoline.exe: stop it so the file can be replaced. (When the service
# started this update, this stops our parent; this process carries on.) Never touch the service named
# 'Echoline': that is the driver.
$svc = Get-Service EcholineSvc -ErrorAction SilentlyContinue
if ($svc -and $svc.Status -ne 'Stopped') { Stop-Service EcholineSvc -Force; $svc.WaitForStatus('Stopped', '00:00:30') }
New-Item -ItemType Directory -Force $dest, "$dest\driver" | Out-Null
# The DLL runs in the DAW. Verify the installed bytes before exposing the three
# machine-wide classes. A new build gets a distinct name even for a same-version repair.

$sourceDll = Join-Path $src 'echoline-asio.dll'
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid package version.' }
$hash = (Get-FileHash -LiteralPath $sourceDll -Algorithm SHA256).Hash
$asioDll = Join-Path $dest "echoline-asio-$version-$hash.dll"
if (-not (Test-Path -LiteralPath $asioDll)) {
    Copy-Item -LiteralPath $sourceDll -Destination $asioDll
}
$sig = Get-AuthenticodeSignature -LiteralPath $asioDll
if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Thumbprint -ne $thumb -or
    (Get-FileHash -LiteralPath $asioDll -Algorithm SHA256).Hash -ne $hash) {
    throw 'The virtual ASIO driver signature or signer is incorrect.'
}
foreach ($i in 0..3) {
    $classId = '{87EC120' + $i + '-953B-4C12-B250-380FC429A315}'
    $name = if ($i -eq 3) { 'Echoline Insert' } else { "Echoline Virtual $($i + 1)" }
    $server = "HKLM:\SOFTWARE\Classes\CLSID\$classId\InprocServer32"
    $key = "HKLM:\SOFTWARE\ASIO\$name"
    New-Item -Path $server -Force | Out-Null
    Set-Item -LiteralPath $server -Value $asioDll
    Set-ItemProperty -LiteralPath $server -Name ThreadingModel -Value 'Apartment'
    New-Item -Path $key -Force | Out-Null
    Set-ItemProperty -LiteralPath $key -Name CLSID -Value $classId
    Set-ItemProperty -LiteralPath $key -Name Description -Value $name
}
# Windows may keep an older version mapped until the DAW closes.
Get-ChildItem -LiteralPath $dest -Filter 'echoline-asio-*.dll' -File |
    Where-Object FullName -ne $asioDll | Remove-Item -ErrorAction SilentlyContinue
Copy-Item "$src\driver\*" "$dest\driver\" -Force
foreach ($f in 'echoline.exe', 'EcholineManager.exe', 'echoline-engine.exe', 'Uninstall.ps1', 'echoline-test.cer', 'README.txt', 'VERSION.txt', 'LICENSE.txt', 'NOTICE.txt') {
    if (Test-Path (Join-Path $src $f)) { Copy-Item (Join-Path $src $f) $dest -Force }
}
$cli = Join-Path $dest 'echoline.exe'

# 4. Driver into the driver store (existing cables move to this version).
Step 'Installing the driver'
& $cli install-driver "$dest\driver\echoline.inf"
if ($LASTEXITCODE -notin 0, 3) { throw "echoline install-driver failed ($LASTEXITCODE)" }
$reboot = $LASTEXITCODE -eq 3

# 5. One cable to start with.
$list = & $cli list | Out-String
if ($list -match 'No cables') {
    Step "Adding the cable '$CableName'"
    & $cli add $CableName
    if ($LASTEXITCODE -notin 0, 3) { throw "echoline add failed ($LASTEXITCODE)" }
    $reboot = $reboot -or $LASTEXITCODE -eq 3
} else {
    Step 'Keeping your existing cables'
}

# 6. Start menu shortcut, PATH (so "echoline" works in any prompt), Settings > Apps entry.
Step 'Registering the app'
$lnk = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Echoline.lnk'
$ws = New-Object -ComObject WScript.Shell
$s = $ws.CreateShortcut($lnk); $s.TargetPath = "$dest\EcholineManager.exe"; $s.WorkingDirectory = $dest; $s.Description = 'Echoline virtual cables'; $s.Save()

$path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
if (($path -split ';') -notcontains $dest) { [Environment]::SetEnvironmentVariable('Path', ($path.TrimEnd(';') + ";$dest"), 'Machine') }

New-Item -Force $arpKey | Out-Null
$uninstallCmd = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$dest\Uninstall.ps1`""
@{
    DisplayName = 'Echoline'; DisplayVersion = $version; Publisher = 'Echoline'
    InstallLocation = $dest; DisplayIcon = "$dest\EcholineManager.exe"
    UninstallString = $uninstallCmd; NoModify = 1; NoRepair = 1
    EstimatedSize = [int]((Get-ChildItem $dest -Recurse | Measure-Object Length -Sum).Sum / 1KB)
    CertStoresAdded = ($addedStores -join ',')    # Uninstall.ps1 removes the certificate only from these
}.GetEnumerator() | ForEach-Object {
    $type = if ($_.Value -is [int]) { 'DWord' } else { 'String' }
    New-ItemProperty -Path $arpKey -Name $_.Key -Value $_.Value -PropertyType $type -Force | Out-Null
}

# 7. The Echoline service (M9): LocalSystem, starts with Windows, restarts if it stops by itself.
#    Signed-in users ask it over \\.\pipe\Echoline to change cables and install updates.
Step 'Registering the Echoline service'
$svcName = 'EcholineSvc'     # never 'Echoline': that is the driver's kernel service
$svcBin = "`"$dest\echoline.exe`" service"
$svcDesc = 'Lets signed-in users add, change and remove Echoline cables and install Echoline updates without administrator rights.'
$cim = Get-CimInstance Win32_Service -Filter "Name='$svcName'"
if (-not $cim) {
    New-Service -Name $svcName -BinaryPathName $svcBin -DisplayName 'Echoline Service' -Description $svcDesc -StartupType Automatic | Out-Null
} else {
    # Repair: the same path, start type and account whatever they were changed to (WMI keeps the quotes intact).
    $r = Invoke-CimMethod -InputObject $cim -MethodName Change -Arguments @{
        PathName = $svcBin; StartMode = 'Automatic'; DisplayName = 'Echoline Service'; StartName = 'LocalSystem'; StartPassword = '' }
    if ($r.ReturnValue -ne 0) { throw "Could not update the Echoline service (Win32_Service.Change returned $($r.ReturnValue))." }
    Set-Service -Name $svcName -Description $svcDesc
}
$out = sc.exe failure $svcName reset= 86400 actions= restart/5000/restart/10000/restart/60000
if ($LASTEXITCODE -ne 0) { throw "sc failure $svcName failed: $out" }
Start-Service $svcName
Write-Host "$svcName is $((Get-Service $svcName).Status)."

Step 'Done'
& $cli list
Write-Host "`nOpen 'Echoline' from the Start menu to see the cables and their meters."
Write-Host "Play into 'Input (<cable>)' and record from 'Output (<cable>)'. 'echoline' works in any new command prompt."
if ($reboot) { Write-Warning 'Windows needs a restart to finish (a cable was in use).' }
if ($StartApp -and -not $Unattended) { Start-Process -FilePath "$dest\EcholineManager.exe" -WorkingDirectory $dest }
if ($Resume) {
    Read-Host "`nPress Enter to close" | Out-Null
    # The copy staged for the restart is no longer needed; delete it once this window has closed.
    $stage = Join-Path $env:ProgramFiles 'Echoline\setup'
    if (Test-Path $stage) { Start-Process cmd -ArgumentList "/c timeout /t 3 >nul & rmdir /s /q `"$stage`"" -WindowStyle Hidden }
}
if ($reboot) { exit 3 }
