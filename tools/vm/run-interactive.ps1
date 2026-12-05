# VM ONLY. Runs one command in the signed-in user's desktop session and waits for it, so
# audio behaves like a normal app's: shared-mode audio from the remote PowerShell session is
# muted, and "Remote Audio" (enhanced session) exists only in the user's own session.
#   powershell -File C:\vcable\run-interactive.ps1 -Exe C:\vcable\echoline_test.exe -Arguments '--seconds 10' -User tester
# Prints the command's output; exit code = the command's exit code (99 = could not run).
param([Parameter(Mandatory)][string]$Exe, [string]$Arguments = '', [Parameter(Mandatory)][string]$User, [int]$TimeoutSeconds = 600)
$ErrorActionPreference = 'Stop'
$id = [guid]::NewGuid().ToString('N').Substring(0, 8)
$out = "C:\vcable\interactive-$id.txt"
$cmd = "C:\vcable\interactive-$id.cmd"
Set-Content $cmd "@`"$Exe`" $Arguments > `"$out`" 2>&1`r`n@echo %ERRORLEVEL% > `"$out.rc`"" -Encoding ASCII
$task = "echoline-interactive-$id"
# /IT: only when the user is signed in, in their session. Runs with their rights (admin in this VM).
schtasks /Create /TN $task /TR "cmd /c `"$cmd`"" /SC ONCE /ST 23:59 /RU $User /IT /RL HIGHEST /F | Out-Null
schtasks /Run /TN $task | Out-Null
$deadline = (Get-Date).AddSeconds($TimeoutSeconds)
while (-not (Test-Path "$out.rc") -and (Get-Date) -lt $deadline) { Start-Sleep 1 }
schtasks /Delete /TN $task /F | Out-Null
if (-not (Test-Path "$out.rc")) { "timed out (is $User signed in to the VM window?)"; exit 99 }
Start-Sleep -Milliseconds 300
Get-Content $out
$rc = [int]((Get-Content "$out.rc") -join '').Trim()
Remove-Item $out, "$out.rc", $cmd -ErrorAction SilentlyContinue
exit $rc
