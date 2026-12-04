# Runs INSIDE the test VM, once, at the first logon (started by autounattend.xml).
# Turns on test signing, installs the test tools, then shuts the VM down so the
# host script can take the 'clean-testmode' checkpoint.
$ErrorActionPreference = 'Continue'
New-Item -ItemType Directory -Force C:\vcable, C:\Tools | Out-Null
Start-Transcript -Path C:\vcable\firstboot.log -Append

# 1. Test signing (Secure Boot is already off in the VM firmware).
bcdedit /set testsigning on

# 2. Keep the VM awake while testing (sleep is tested on purpose, not by accident).
powercfg /change standby-timeout-ac 0
powercfg /change monitor-timeout-ac 0

# 3. Test tools via winget. winget can take a few minutes to appear after first logon.
$deadline = (Get-Date).AddMinutes(20)
while (-not (Get-Command winget -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) {
    Write-Host "Waiting for winget..."
    Start-Sleep -Seconds 20
}
if (Get-Command winget -ErrorAction SilentlyContinue) {
    foreach ($id in 'Audacity.Audacity', 'Microsoft.Sysinternals.DebugView') {
        for ($try = 1; $try -le 3; $try++) {
            winget install --id $id --exact --silent --accept-package-agreements --accept-source-agreements --disable-interactivity
            if ($LASTEXITCODE -eq 0) { break }
            Start-Sleep -Seconds 30
        }
        "winget $id exit $LASTEXITCODE" | Out-File -Append C:\vcable\firstboot-tools.txt
    }
} else {
    "winget not available; install Audacity and DebugView by hand (see docs\VM-TEST-M1.md 0.9)" |
        Out-File -Append C:\vcable\firstboot-tools.txt
}

"First-boot setup finished $(Get-Date -Format s)" | Out-File C:\vcable\SETUP-DONE.txt
Stop-Transcript

# 4. Power off; the host script waits for this, then takes the checkpoint.
shutdown /s /t 15 /c "Virtual Cable test VM setup finished"
