# Echoline uninstaller. Settings > Apps > Echoline > Uninstall runs this, or from an elevated PowerShell:
#   powershell -ExecutionPolicy Bypass -File "C:\Program Files\Echoline\Uninstall.ps1" [-TestModeOff | -KeepTestMode]
# Removes the Echoline service, every cable, the driver package, the app files, the shortcut, the PATH entry and the
# test certificate (only from the stores the installer added it to), then asks whether to turn
# test mode off again (-TestModeOff / -KeepTestMode answer that without asking).
#Requires -RunAsAdministrator
param([switch]$TestModeOff, [switch]$KeepTestMode)
$ErrorActionPreference = 'Stop'
$dest = Join-Path $env:ProgramFiles 'Echoline'
$arpKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Echoline'
Set-Location $env:TEMP          # nothing may hold the install folder open

if (-not [Environment]::Is64BitProcess) { throw 'Uninstall with 64-bit PowerShell.' }
# Remove only our registrations. A running DAW can finish with its loaded DLL.
foreach ($i in 0..3) {
    $classId = '{87EC120' + $i + '-953B-4C12-B250-380FC429A315}'
    $name = if ($i -eq 3) { 'Echoline Insert' } else { "Echoline Virtual $($i + 1)" }
    $key = "HKLM:\SOFTWARE\ASIO\$name"
    if ((Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue).CLSID -eq $classId) {
        Remove-Item -LiteralPath $key -Recurse -Force
    }
    $class = "HKLM:\SOFTWARE\Classes\CLSID\$classId"
    if (Test-Path -LiteralPath $class) { Remove-Item -LiteralPath $class -Recurse -Force }
}
Get-Process EcholineManager, echoline-engine -ErrorAction SilentlyContinue | Stop-Process -Force
Unregister-ScheduledTask -TaskName 'Echoline - finish install' -Confirm:$false -ErrorAction SilentlyContinue
# 0. The Echoline service (M9) first: it runs echoline.exe from the install folder. Never touch the
#    service named 'Echoline': that is the driver, which 'uninstall-driver' removes properly below.
if (Get-Service EcholineSvc -ErrorAction SilentlyContinue) {
    Stop-Service EcholineSvc -Force -ErrorAction SilentlyContinue
    (Get-Service EcholineSvc).WaitForStatus('Stopped', '00:00:30')
    $out = sc.exe delete EcholineSvc
    if ($LASTEXITCODE -notin 0, 1072) { throw "Could not remove the Echoline service: $out" }   # 1072: already marked for deletion
    Write-Host 'Removed the Echoline service.'
}
Start-Sleep -Milliseconds 500

# 1. Cables and driver package (run the CLI from a temp copy so the folder can be deleted).
$reboot = $false
$cli = Join-Path $dest 'echoline.exe'
if (-not (Test-Path $cli)) { $cli = Join-Path $PSScriptRoot 'echoline.exe' }
if (Test-Path $cli) {
    $tmp = Join-Path $env:TEMP "echoline-uninstall-$PID.exe"
    Copy-Item $cli $tmp -Force
    & $tmp uninstall-driver
    $rc = $LASTEXITCODE
    Remove-Item $tmp -Force -ErrorAction SilentlyContinue
    if ($rc -notin 0, 3) { throw "echoline uninstall-driver failed ($rc); nothing else was removed." }
    $reboot = $rc -eq 3
} else {
    Write-Warning "echoline.exe not found; skipping cable and driver removal."
}

# 2. Certificate, only from the stores the installer added it to.
$stores = ''
if (Test-Path $arpKey) { $stores = (Get-ItemProperty $arpKey).CertStoresAdded }
$cer = Join-Path $dest 'echoline-test.cer'
if ($stores -and (Test-Path $cer)) {
    $thumb = (New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 $cer).Thumbprint
    foreach ($store in $stores -split ',') {
        if ($store -and (Test-Path "Cert:\LocalMachine\$store\$thumb")) { certutil -delstore $store $thumb | Out-Null }
    }
    Write-Host "Removed the Echoline test certificate from: $stores"
}

# 3. Shortcut, PATH, Settings > Apps entry, files.
Remove-Item (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Echoline.lnk') -Force -ErrorAction SilentlyContinue
$path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
$kept = ($path -split ';' | Where-Object { $_ -and $_ -ne $dest }) -join ';'
if ($kept -ne $path.TrimEnd(';')) { [Environment]::SetEnvironmentVariable('Path', $kept, 'Machine') }
Remove-Item $arpKey -Recurse -Force -ErrorAction SilentlyContinue
if (Test-Path -LiteralPath $dest) {
    foreach ($item in Get-ChildItem -LiteralPath $dest -Force) {
        try { Remove-Item -LiteralPath $item.FullName -Recurse -Force }
        catch {
            if ($item.Name -notmatch '^echoline-asio-\d+\.\d+\.\d+-[0-9A-F]{64}\.dll$') { throw }
            Write-Warning "Windows is still using $($item.Name). Remove it after closing the DAW."
        }
    }
    if (-not (Get-ChildItem -LiteralPath $dest -Force)) { Remove-Item -LiteralPath $dest -Force }
}
Remove-Item (Join-Path $env:ProgramData 'Echoline') -Recurse -Force -ErrorAction SilentlyContinue
Write-Host 'Echoline is uninstalled.' -ForegroundColor Green
Write-Host 'Your mixer and app settings stay in %APPDATA%\Echoline. Delete that folder if you do not need them.'

# 4. Test mode: only Echoline's installer may have turned it on, but other software can need it too.
if ((bcdedit /enum '{current}' | Out-String) -match 'testsigning\s+Yes') {
    $off = $TestModeOff
    if (-not $TestModeOff -and -not $KeepTestMode) {
        Write-Host "`nTest mode is still on. Turn it off unless other software you use needs it."
        do { $a = (Read-Host 'Turn test mode off? [Y/N]').Trim().ToUpperInvariant() } while ($a -notin 'Y', 'N', 'YES', 'NO')
        $off = $a.StartsWith('Y')
    }
    if ($off) {
        $bl = $null; try { $bl = Get-BitLockerVolume -MountPoint $env:SystemDrive -ErrorAction Stop } catch { }   # no BitLocker module/CIM: nothing to pause
        if ($bl -and $bl.ProtectionStatus -eq 'On') { Suspend-BitLocker -MountPoint $env:SystemDrive -RebootCount 1 | Out-Null }
        bcdedit /set testsigning off | Out-Null
        Write-Host 'Test mode turns off at the next restart.'
        $reboot = $true
    }
}
if ($reboot) { Write-Warning 'Restart Windows to finish.'; exit 3 }
