# HOST script (run in an elevated PowerShell). Creates the Virtual Cable test VM in Hyper-V,
# installs Windows 11 unattended, turns on test signing, installs Audacity + DebugView,
# and takes the 'clean-testmode' checkpoint. Hands-off after you start it (~30-60 min).
#
#   .\tools\new-test-vm.ps1 -IsoPath C:\Users\you\Downloads\Windows11.iso
#
# Options: -VMName VCable-Test  -Locale en-US  -Edition "Windows 11 Pro"
#          -MemoryGB 4  -Cpu 2  -DiskGB 64  -VhdFolder <path>
# -Locale must match the ISO language (en-US for "English (United States)", en-GB for
# "English International", ...). The VM login is saved to out\vm\<VMName>-login.txt.
#Requires -RunAsAdministrator
param(
    [Parameter(Mandatory)] [string]$IsoPath,
    [string]$VMName   = 'VCable-Test',
    [string]$Locale   = 'en-US',
    [string]$Edition  = 'Windows 11 Pro',
    [int]$MemoryGB    = 4,
    [int]$Cpu         = 2,
    [int]$DiskGB      = 64,
    [string]$VhdFolder
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$work = Join-Path $root "out\vm"
New-Item -ItemType Directory -Force $work | Out-Null

function Step($msg) { Write-Host "`n== $msg" -ForegroundColor Cyan }

# ---------------------------------------------------------------- 0. Prerequisites
Step "Checking prerequisites"
# dism.exe instead of Get-/Enable-WindowsOptionalFeature: those DISM cmdlets fail with
# "Class not registered" in PowerShell 7. dism.exe works in every PowerShell.
# /English keeps the output parseable on non-English Windows.
$info = & dism.exe /English /Online /Get-FeatureInfo /FeatureName:Microsoft-Hyper-V-All 2>&1 | Out-String
if ($LASTEXITCODE -ne 0) { throw "dism.exe could not query Hyper-V (exit $LASTEXITCODE):`n$info" }
$state = if ($info -match '(?m)^State\s*:\s*(.+?)\s*$') { $Matches[1] } else { 'Unknown' }
Write-Host "Hyper-V feature state: $state"
if ($state -eq 'Enable Pending') {
    Write-Warning "Hyper-V is installed but waiting for a reboot. Reboot the PC, then run this script again."
    exit 2
}
if ($state -ne 'Enabled') {
    Write-Host "Hyper-V is not enabled. Enabling it now (takes a few minutes, then needs a reboot)..."
    & dism.exe /English /Online /Enable-Feature /FeatureName:Microsoft-Hyper-V-All /All /NoRestart
    if ($LASTEXITCODE -ne 0 -and $LASTEXITCODE -ne 3010) { throw "Enabling Hyper-V failed (dism exit $LASTEXITCODE)." }
    Write-Warning "Hyper-V enabled. Reboot the PC, then run this script again with the same arguments."
    exit 2
}
Import-Module Hyper-V
$IsoPath = (Resolve-Path $IsoPath).Path
if ((Get-Item $IsoPath).Length -lt 3GB) { throw "$IsoPath does not look like a Windows 11 ISO (too small)." }
if (Get-VM -Name $VMName -ErrorAction SilentlyContinue) {
    throw "A VM named '$VMName' already exists. Delete it in Hyper-V Manager (or pick -VMName) and run again."
}
$switch = Get-VMSwitch -Name 'Default Switch' -ErrorAction SilentlyContinue
if (-not $switch) { throw "Hyper-V 'Default Switch' not found. Open Hyper-V Manager once, or create an external switch and edit this script." }
if (-not $VhdFolder) { $VhdFolder = (Get-VMHost).VirtualHardDiskPath }
New-Item -ItemType Directory -Force $VhdFolder | Out-Null
$vhdPath = Join-Path $VhdFolder "$VMName.vhdx"
if (Test-Path $vhdPath) { throw "$vhdPath already exists. Remove it or pick another -VMName." }

# Check that the ISO actually contains the requested edition (mounts it read-only for a moment).
$mount = Mount-DiskImage -ImagePath $IsoPath -PassThru
try {
    $drive = ($mount | Get-Volume).DriveLetter
    $wim = @("${drive}:\sources\install.wim", "${drive}:\sources\install.esd") | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $wim) { throw "No sources\install.wim/.esd on the ISO - not a Windows install ISO?" }
    # Read the edition names from the WIM/ESD header's XML block (Get-WindowsImage is a
    # DISM cmdlet and fails in PowerShell 7). Header field rhXmlData sits at offset 72:
    # 7-byte size, 1 flag byte, 8-byte offset; the XML is UTF-16 and never compressed.
    $fs = [IO.File]::OpenRead($wim)
    try {
        $br = New-Object IO.BinaryReader($fs)
        $fs.Position = 72
        $hdr = $br.ReadBytes(24)
        $xmlSize = [BitConverter]::ToInt64([byte[]]($hdr[0..6] + [byte]0), 0)
        $xmlOff  = [BitConverter]::ToInt64($hdr, 8)
        $fs.Position = $xmlOff
        $wimXml = [xml]([Text.Encoding]::Unicode.GetString($br.ReadBytes([int]$xmlSize)).TrimStart([char]0xFEFF))
    } finally { $fs.Close() }
    $editions = @($wimXml.WIM.IMAGE | ForEach-Object { $_.NAME })
    if ($editions -notcontains $Edition) {
        throw "Edition '$Edition' is not on this ISO. Available: $($editions -join ', '). Re-run with -Edition '<one of these>'."
    }
    Write-Host "ISO OK: contains '$Edition'"
} finally {
    Dismount-DiskImage -ImagePath $IsoPath | Out-Null
}

# ---------------------------------------------------------------- 1. Test account
Step "Creating the VM login"
$user = 'tester'
$chars = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789'
$password = -join (1..16 | ForEach-Object { $chars[(Get-Random -Maximum $chars.Length)] })   # XML-safe characters only
$loginFile = Join-Path $work "$VMName-login.txt"
"VM: $VMName`r`nUser: $user`r`nPassword: $password`r`n(test VM only; generated by tools\new-test-vm.ps1)" | Set-Content $loginFile
Write-Host "Login saved to $loginFile"

# ---------------------------------------------------------------- 2. Answer ISO
Step "Building the answer ISO (autounattend.xml + first-boot script)"
$stage = Join-Path $work "answer-$VMName"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
$xml = Get-Content (Join-Path $PSScriptRoot 'vmsetup\autounattend.template.xml') -Raw
$xml = $xml.Replace('__LOCALE__', $Locale).Replace('__USER__', $user).Replace('__PASSWORD__', $password).Replace('__EDITION__', $Edition)
$null = [xml]$xml   # fail early if the result is not well-formed XML
Set-Content -Path (Join-Path $stage 'autounattend.xml') -Value $xml -Encoding UTF8
Copy-Item (Join-Path $PSScriptRoot 'vmsetup\vcable-firstboot.ps1') $stage

if (-not ('EcholineIso' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
public static class EcholineIso {
    public static void Write(string path, object comStream, int blockSize, int totalBlocks) {
        IStream src = (IStream)comStream;
        byte[] buf = new byte[blockSize];
        IntPtr read = Marshal.AllocHGlobal(sizeof(int));
        try {
            using (FileStream dst = File.Create(path)) {
                for (int i = 0; i < totalBlocks; i++) {
                    src.Read(buf, blockSize, read);
                    dst.Write(buf, 0, blockSize);
                }
            }
        } finally { Marshal.FreeHGlobal(read); }
    }
}
'@
}
$answerIso = Join-Path $work "$VMName-answer.iso"
$fsi = New-Object -ComObject IMAPI2FS.MsftFileSystemImage
$fsi.FileSystemsToCreate = 3            # ISO9660 + Joliet
$fsi.VolumeName = 'ECHOLINE_ANSWER'
$fsi.Root.AddTree($stage, $false)
$img = $fsi.CreateResultImage()
[EcholineIso]::Write($answerIso, $img.ImageStream, $img.BlockSize, $img.TotalBlocks)
Write-Host "Answer ISO: $answerIso"

# ---------------------------------------------------------------- 3. VM
Step "Creating VM '$VMName' (Gen 2, TPM, Secure Boot OFF, $MemoryGB GB, $Cpu CPU, $DiskGB GB)"
New-VM -Name $VMName -Generation 2 -MemoryStartupBytes ($MemoryGB * 1GB) `
       -NewVHDPath $vhdPath -NewVHDSizeBytes ($DiskGB * 1GB) -SwitchName $switch.Name | Out-Null
Set-VMMemory    -VMName $VMName -DynamicMemoryEnabled $false
Set-VMProcessor -VMName $VMName -Count $Cpu
Set-VM          -Name $VMName -AutomaticCheckpointsEnabled $false -CheckpointType Standard
Set-VMKeyProtector -VMName $VMName -NewLocalKeyProtector
Enable-VMTPM    -VMName $VMName
Set-VMFirmware  -VMName $VMName -EnableSecureBoot Off          # test-signed drivers need this
Enable-VMIntegrationService -VMName $VMName -Name 'Guest Service Interface'   # host -> VM file copy
Set-VMHost -EnableEnhancedSessionMode $true                     # sound (Remote Audio) + clipboard

$winDvd = Add-VMDvdDrive -VMName $VMName -Path $IsoPath -Passthru
Add-VMDvdDrive -VMName $VMName -Path $answerIso
Set-VMFirmware -VMName $VMName -FirstBootDevice $winDvd

# ---------------------------------------------------------------- 4. Boot + press a key for "Press any key to boot from CD"
Step "Starting the VM and installing Windows (unattended)"
Start-VM -Name $VMName
$cs = Get-CimInstance -Namespace root\virtualization\v2 -ClassName Msvm_ComputerSystem -Filter "ElementName='$VMName'"
$kb = Get-CimAssociatedInstance -InputObject $cs -ResultClassName Msvm_Keyboard
for ($i = 0; $i -lt 30; $i++) {
    Invoke-CimMethod -InputObject $kb -MethodName TypeKey -Arguments @{ keyCode = [uint32]13 } -ErrorAction SilentlyContinue | Out-Null
    Start-Sleep -Milliseconds 500
}
Write-Host "Windows setup is running. You can watch it: Hyper-V Manager -> double-click '$VMName'."
Write-Host "Do not type anything in the VM; it reboots a few times and powers off when finished."

# ---------------------------------------------------------------- 5. Wait for the first-boot script to power the VM off
$deadline = (Get-Date).AddMinutes(150)
$started = Get-Date
while ((Get-VM -Name $VMName).State -ne 'Off') {
    if ((Get-Date) -gt $deadline) { throw "Timed out after 150 minutes. Open the VM window to see where setup stopped." }
    $mins = [int]((Get-Date) - $started).TotalMinutes
    Write-Progress -Activity "Installing Windows in $VMName" -Status "$mins min elapsed (usually 30-60)"
    Start-Sleep -Seconds 30
}
Write-Progress -Activity "Installing Windows in $VMName" -Completed

# ---------------------------------------------------------------- 6. Eject media, checkpoint
Step "Ejecting install media and taking the 'clean-testmode' checkpoint"
Get-VMDvdDrive -VMName $VMName | Remove-VMDvdDrive
Set-VMFirmware -VMName $VMName -FirstBootDevice (Get-VMHardDiskDrive -VMName $VMName | Select-Object -First 1)
Checkpoint-VM -Name $VMName -SnapshotName 'clean-testmode'

Step "Done"
Write-Host "VM '$VMName' is ready, with test signing on and the clean-testmode checkpoint."
Write-Host "Login: see $loginFile"
Write-Host "Connect: Hyper-V Manager -> right-click '$VMName' -> Connect (Show Options -> Local Resources -> Remote audio -> Play on this computer)."
