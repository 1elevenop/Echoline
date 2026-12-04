# VM ONLY. Run in an elevated PowerShell from the bundle folder:  .\install.ps1
# Trusts the test certificate, installs one cable (ROOT\VirtualAudioCable) and shows its status.
#Requires -RunAsAdministrator
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$hwid = 'ROOT\VirtualAudioCable'

# 1. Test signing must be on (and Secure Boot off), or the driver will not load (Code 52).
$bcd = bcdedit /enum '{current}' | Out-String
if ($bcd -notmatch 'testsigning\s+Yes') {
    Write-Warning "Test signing is OFF. Run:  bcdedit /set testsigning on   then reboot, and run this script again."
    Write-Warning "If bcdedit says the value is protected by Secure Boot policy, turn Secure Boot off in the VM settings first."
    exit 1
}

# 2. Trust the test certificate (avoids the 'Windows can't verify the publisher' prompt).
foreach ($store in 'Root', 'TrustedPublisher') {
    Import-Certificate -FilePath .\VirtualCableTest.cer -CertStoreLocation "Cert:\LocalMachine\$store" | Out-Null
}
Write-Host "Test certificate trusted."

# 3. Refuse to create a second device: M1 supports exactly one cable (one adapter instance).
$existing = Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $hwid }
if ($existing) {
    Write-Warning "A Virtual Audio Cable device already exists. Run .\uninstall.ps1 first."
    $existing | Format-Table Status, FriendlyName, InstanceId -AutoSize
    exit 1
}

# 4. Create the root-enumerated device and install the driver.
.\devcon.exe install .\package\SimpleAudioSample.inf $hwid
if ($LASTEXITCODE -ne 0) { throw "devcon install failed ($LASTEXITCODE)" }

Start-Sleep -Seconds 3
.\status.ps1
