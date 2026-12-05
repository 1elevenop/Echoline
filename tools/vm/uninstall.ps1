# VM ONLY. Elevated:  .\uninstall.ps1
# Removes every Virtual Audio Cable device and deletes the driver package from the driver store.
#Requires -RunAsAdministrator
Set-Location $PSScriptRoot
$hwid = 'ROOT\VirtualAudioCable'

.\devcon.exe remove $hwid

# Delete our package(s) from the driver store (published as oemNN.inf).
$text = pnputil /enum-drivers | Out-String
$blocks = $text -split "(\r?\n){2,}"
foreach ($b in $blocks) {
    if ($b -match 'Original Name:\s+(simpleaudiosample|echoline)\.inf' -and $b -match 'Published Name:\s+(oem\d+\.inf)') {
        $oem = $Matches[1]
        Write-Host "Deleting driver package $oem"
        pnputil /delete-driver $oem /uninstall /force
    }
}
Write-Host "Done. A reboot is only needed if the device was still in use."
