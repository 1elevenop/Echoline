# HOST script (elevated PowerShell). Builds the VM bundle and copies it into the test VM
# at C:\vcable\ through Hyper-V Guest Services (no clipboard or network share needed).
#
#   .\tools\copy-bundle-to-vm.ps1 [-VMName VCable-Test] [-Configuration Debug|Release] [-NoBuild]
#Requires -RunAsAdministrator
param(
    [string]$VMName = 'VCable-Test',
    [ValidateSet('Debug', 'Release')] [string]$Configuration = 'Debug',
    [switch]$NoBuild
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V

& (Join-Path $PSScriptRoot 'make-vm-bundle.ps1') -Configuration $Configuration -NoBuild:$NoBuild
$bundle = Join-Path $root "out\vm-bundle-$Configuration"

$vm = Get-VM -Name $VMName
Enable-VMIntegrationService -VMName $VMName -Name 'Guest Service Interface'
if ($vm.State -ne 'Running') {
    Write-Host "Starting $VMName..."
    Start-VM -Name $VMName
}

# Wait until Windows in the VM is up (heartbeat OK) and guest services respond.
$deadline = (Get-Date).AddMinutes(10)
do {
    Start-Sleep -Seconds 5
    $hb = (Get-VMIntegrationService -VMName $VMName -Name 'Heartbeat').PrimaryStatusDescription
    $gs = (Get-VMIntegrationService -VMName $VMName -Name 'Guest Service Interface').PrimaryStatusDescription
    if ((Get-Date) -gt $deadline) { throw "VM did not become ready (heartbeat '$hb', guest services '$gs'). Log in to the VM once and retry." }
} until ($hb -eq 'OK' -and $gs -eq 'OK')

Get-ChildItem -Recurse -File $bundle | ForEach-Object {
    $rel = $_.FullName.Substring($bundle.Length).TrimStart('\')
    $dest = "C:\vcable\$rel"
    Copy-VMFile -Name $VMName -SourcePath $_.FullName -DestinationPath $dest -FileSource Host -CreateFullPath -Force
    Write-Host "copied $rel"
}
Write-Host "`nBundle is in C:\vcable inside '$VMName'. Connect (Enhanced Session) and run, as Administrator:"
Write-Host "  cd C:\vcable; Set-ExecutionPolicy -Scope Process Bypass; .\install.ps1"
