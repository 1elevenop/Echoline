# HOST script (elevated PowerShell on YOUR PC). Copies the newest blue-screen minidump out
# of the test VM to out\vm\dumps\ and, if a kernel debugger (cdb.exe) is installed on this
# PC, analyzes it against our driver's symbols into out\vm\dumps\analysis.txt.
#
#   .\tools\get-crash-dump.ps1
#
# Debugger: install WinDbg once with   winget install Microsoft.WinDbg
#Requires -RunAsAdministrator
param(
    [string]$VMName = 'VCable-Test',
    [ValidateSet('Debug', 'Release')] [string]$Configuration = 'Debug'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Import-Module Hyper-V
$dumpDir = Join-Path $root 'out\vm\dumps'
New-Item -ItemType Directory -Force $dumpDir | Out-Null

$login = Get-Content (Join-Path $root "out\vm\$VMName-login.txt")
$user = ($login | Where-Object { $_ -like 'User:*' }) -replace '^User:\s*', ''
$pass = ($login | Where-Object { $_ -like 'Password:*' }) -replace '^Password:\s*', ''
$cred = New-Object System.Management.Automation.PSCredential(".\$user", (ConvertTo-SecureString $pass -AsPlainText -Force))

if ((Get-VM -Name $VMName).State -ne 'Running') { Start-VM -Name $VMName }
$session = $null
$deadline = (Get-Date).AddMinutes(10)
while (-not $session) {
    try { $session = New-PSSession -VMName $VMName -Credential $cred -ErrorAction Stop }
    catch { if ((Get-Date) -gt $deadline) { throw }; Start-Sleep -Seconds 5 }
}
try {
    $newest = Invoke-Command -Session $session {
        Get-ChildItem C:\Windows\Minidump\*.dmp -ErrorAction SilentlyContinue |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
    }
    if (-not $newest) { throw "No minidump found in C:\Windows\Minidump in the VM." }
    $local = Join-Path $dumpDir (Split-Path $newest -Leaf)
    Copy-Item -FromSession $session -Path $newest -Destination $local -Force
    Write-Host "Copied $newest -> $local" -ForegroundColor Green
}
finally { Remove-PSSession $session -ErrorAction SilentlyContinue }

# ---------------------------------------------------------------- find cdb.exe
$cdb = $null
$sdk = "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\cdb.exe"
if (Test-Path $sdk) { $cdb = $sdk }
if (-not $cdb) {
    $pkg = Get-AppxPackage -Name Microsoft.WinDbg -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($pkg) {
        foreach ($rel in 'amd64\cdb.exe', 'x64\cdb.exe', 'cdb.exe') {
            $p = Join-Path $pkg.InstallLocation $rel
            if (Test-Path $p) { $cdb = $p; break }
        }
    }
}
if (-not $cdb) {
    Write-Host "`nNo kernel debugger found on this PC. Install it once, then run this script again:" -ForegroundColor Yellow
    Write-Host "  winget install Microsoft.WinDbg"
    Write-Host "The dump is already saved at $local"
    exit 1
}

# ---------------------------------------------------------------- analyze
$symDir = Join-Path $root "driver\Source\Main\x64\$Configuration"
$cache = Join-Path $root 'out\symcache'
$sympath = "$symDir;srv*$cache*https://msdl.microsoft.com/download/symbols"
$analysis = Join-Path $dumpDir 'analysis.txt'
Write-Host "Analyzing with $cdb (first run downloads Windows symbols, a minute or two)..."
& $cdb -z $local -y $sympath -i $symDir -lines -c ".symfix+ $cache; .sympath+ $symDir; .reload; !analyze -v; .ecxr; kn 30; lmvm SimpleAudioSample; q" 2>&1 |
    Set-Content $analysis
Write-Host "Analysis saved to $analysis" -ForegroundColor Green
Select-String -Path $analysis -Pattern 'BUGCHECK_CODE|EXCEPTION_CODE|FAULTING_SOURCE|SYMBOL_NAME|MODULE_NAME|FAILURE_BUCKET_ID|STACK_TEXT' |
    ForEach-Object { $_.Line }
Write-Host "`nTell Claude it's done (Claude reads $analysis)."
