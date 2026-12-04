# HOST script (elevated PowerShell on YOUR PC, not in the VM).
# Installs the Virtual Cable driver INSIDE the test VM without touching the VM window:
# copies the bundle to C:\vcable, trusts the test certificate, creates the cable device,
# and prints the device status + audio endpoints here. Uses Hyper-V PowerShell Direct with
# the test login that new-test-vm.ps1 saved in out\vm\<VMName>-login.txt.
#
#   .\tools\install-in-vm.ps1                 # uses the already-built Debug package
#   .\tools\install-in-vm.ps1 -Build          # rebuild the driver first
#   .\tools\install-in-vm.ps1 -Reinstall      # remove an existing cable device first
#Requires -RunAsAdministrator
param(
    [string]$VMName = 'VCable-Test',
    [ValidateSet('Debug', 'Release')] [string]$Configuration = 'Debug',
    [switch]$Build,
    [switch]$Reinstall
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
function Step($msg) { Write-Host "`n== $msg" -ForegroundColor Cyan }

# ---------------------------------------------------------------- bundle
Step "Preparing the bundle"
& (Join-Path $PSScriptRoot 'make-vm-bundle.ps1') -Configuration $Configuration -NoBuild:(-not $Build) | Out-Null
$bundle = Join-Path $root "out\vm-bundle-$Configuration"
if (-not (Test-Path "$bundle\package\SimpleAudioSample.sys")) { throw "No driver package in $bundle. Run .\build.ps1 (or add -Build)." }
Write-Host (Get-Content "$bundle\BUILD-INFO.txt" -Raw)

# ---------------------------------------------------------------- login
$loginFile = Join-Path $root "out\vm\$VMName-login.txt"
if (-not (Test-Path $loginFile)) { throw "$loginFile not found (it is created by tools\new-test-vm.ps1)." }
$login = Get-Content $loginFile
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))

# ---------------------------------------------------------------- VM up
Step "Connecting to '$VMName'"
if ((Get-VM -Name $VMName).State -ne 'Running') { Write-Host "Starting VM..."; Start-VM -Name $VMName }
$session = $null
$deadline = (Get-Date).AddMinutes(10)
while (-not $session) {
    try { $session = New-PSSession -VMName $VMName -Credential $cred -ErrorAction Stop }
    catch {
        if ((Get-Date) -gt $deadline) { throw "Could not open a PowerShell Direct session to '$VMName': $($_.Exception.Message)" }
        Write-Host "  waiting for Windows in the VM..."
        Start-Sleep -Seconds 10
    }
}
Write-Host "Connected."

try {
    # ------------------------------------------------------------ copy
    Step "Copying the bundle to C:\vcable in the VM"
    Invoke-Command -Session $session { New-Item -ItemType Directory -Force C:\vcable | Out-Null }
    Copy-Item -ToSession $session -Path "$bundle\*" -Destination 'C:\vcable' -Recurse -Force
    Invoke-Command -Session $session { Get-ChildItem C:\vcable -Recurse -File | ForEach-Object { "  " + $_.FullName } }

    # ------------------------------------------------------------ install
    Step "Installing the cable inside the VM"
    Invoke-Command -Session $session -ArgumentList ([bool]$Reinstall) -ScriptBlock {
        param($Reinstall)
        $ErrorActionPreference = 'Stop'
        Set-Location C:\vcable
        $hwid = 'ROOT\VirtualAudioCable'

        $bcd = bcdedit /enum '{current}' | Out-String
        if ($bcd -notmatch 'testsigning\s+Yes') { throw "Test signing is OFF in the VM. Run 'bcdedit /set testsigning on' in the VM and reboot it." }
        Write-Host "Test signing: on"

        foreach ($store in 'Root', 'TrustedPublisher') {
            $out = certutil -addstore -f $store .\VirtualCableTest.cer 2>&1 | Out-String
            if ($LASTEXITCODE -ne 0) { throw "certutil -addstore $store failed (exit $LASTEXITCODE):`n$out" }
        }
        Write-Host "Test certificate trusted (Root + TrustedPublisher)."

        $existing = Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $hwid }
        if ($existing -and $Reinstall) {
            Write-Host "Removing the existing cable device..."
            .\devcon.exe remove $hwid | Out-Host
            Start-Sleep -Seconds 3
            $existing = $null
        }
        if ($existing) {
            Write-Host "A cable device already exists; updating its driver instead of adding a second one."
            .\devcon.exe update .\package\SimpleAudioSample.inf $hwid | Out-Host
        } else {
            .\devcon.exe install .\package\SimpleAudioSample.inf $hwid | Out-Host
        }
        Write-Host "devcon exit code: $LASTEXITCODE (0 = OK, 1 = OK but reboot needed)"
        Start-Sleep -Seconds 5
    }

    # ------------------------------------------------------------ status
    Step "Result"
    Invoke-Command -Session $session -ScriptBlock {
        $hwid = 'ROOT\VirtualAudioCable'
        $dev = Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $hwid }
        if (-not $dev) { Write-Warning "No Virtual Audio Cable device found in the VM."; return }
        foreach ($d in $dev) {
            $code = (Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_ProblemCode' -ErrorAction SilentlyContinue).Data
            "Device:      $($d.FriendlyName)"
            "Status:      $($d.Status)"
            "ProblemCode: $code   (0 = OK, 52 = signature not trusted, 10 = failed to start)"
            "InstanceId:  $($d.InstanceId)"
        }
        ""
        "Audio endpoints in the VM (all of them):"
        Get-PnpDevice -Class AudioEndpoint -ErrorAction SilentlyContinue |
            Sort-Object FriendlyName |
            ForEach-Object { "  [{0}] {1}" -f $_.Status, $_.FriendlyName }
    } | Out-Host
}
finally {
    Remove-PSSession $session -ErrorAction SilentlyContinue
}

Write-Host "`nNext: in the VM window, open mmsys.cpl and follow docs\VM-TEST-M1.md Part 3 and 4." -ForegroundColor Green
Write-Host "Paste the 'Result' section above to Claude."
