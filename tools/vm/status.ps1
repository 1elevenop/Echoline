# VM ONLY. Shows the cable device, its driver problem code, and the audio endpoints it created.
$hwid = 'ROOT\VirtualAudioCable'

$dev = Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $hwid }
if (-not $dev) { Write-Warning "No Virtual Audio Cable device found."; return }

Write-Host "`n== Device ==" -ForegroundColor Cyan
foreach ($d in $dev) {
    $code = (Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName 'DEVPKEY_Device_ProblemCode' -ErrorAction SilentlyContinue).Data
    [pscustomobject]@{ Status = $d.Status; ProblemCode = $code; Name = $d.FriendlyName; InstanceId = $d.InstanceId } | Format-List
}
Write-Host "ProblemCode 0 = OK. 52 = signature not trusted (test signing / cert). 10 = failed to start (send the debug log)."

Write-Host "`n== Audio endpoints ==" -ForegroundColor Cyan
Get-PnpDevice -Class AudioEndpoint -ErrorAction SilentlyContinue |
    Where-Object { $_.FriendlyName -match 'CABLE|Virtual Audio Cable' } |
    Format-Table Status, FriendlyName, InstanceId -AutoSize

Write-Host "Expected: one playback endpoint for CABLE Input and one recording endpoint for CABLE Output."
Write-Host "If the names look generic (e.g. 'Speakers (Virtual Audio Cable (WDM))'), note the exact text in the report."
