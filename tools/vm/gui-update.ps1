# VM script, run as the signed-in user (standarduser-in-vm.ps1 -UpdateTo): updates the running
# Echoline app the way a person does, through UI Automation: Settings > Check now > Install > confirm.
# Prints APPQUIT when the app has handed the update to the service and closed itself.
param([string]$To)
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [System.Windows.Automation.AutomationElement]
$tree = [System.Windows.Automation.TreeScope]
$p = $null
for ($i = 0; $i -lt 40 -and -not $p; $i++) { $p = Get-Process EcholineManager -ErrorAction SilentlyContinue | Select-Object -First 1; if (-not $p) { Start-Sleep 1 } }
if (-not $p) { 'NOPROCESS'; exit 1 }
"PID=$($p.Id)"
$byPid = New-Object System.Windows.Automation.PropertyCondition($A::ProcessIdProperty, $p.Id)

# The enabled element with this automation ID (its x:Name) in any window of the app, or nothing.
function Find([string]$id, [int]$seconds) {
    $c = New-Object System.Windows.Automation.PropertyCondition($A::AutomationIdProperty, $id)
    for ($i = 0; $i -lt $seconds * 2; $i++) {
        foreach ($w in $A::RootElement.FindAll($tree::Children, $byPid)) {
            $e = $w.FindFirst($tree::Descendants, $c)
            if ($e -and $e.Current.IsEnabled) { return $e }
        }
        Start-Sleep -Milliseconds 500
    }
}
function Status { $t = Find 'UpdateStatus' 2; if ($t) { "STATUS=$($t.Current.Name)" } else { 'STATUS=?' } }
function Click([string]$id, [int]$seconds) {
    $e = Find $id $seconds
    if (-not $e) { "NOTFOUND=$id"; Status; exit 1 }
    "CLICK=$id"
    $e.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}

$nav = Find 'NavSettings' 40
if (-not $nav) { 'NOTFOUND=NavSettings'; exit 1 }
$nav.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
Click 'CheckUpdateButton' 15
$install = Find 'InstallUpdateButton' 60
Status
if (-not $install -or $install.Current.Name -ne "Install $To") { "OFFER=$(if ($install) { $install.Current.Name } else { 'none' })"; exit 1 }
Click 'InstallUpdateButton' 5
Click 'OkButton' 20
# The service downloads and checks the release first; then the app quits by itself.
for ($i = 0; $i -lt 600 -and -not $p.HasExited; $i++) { Start-Sleep 1 }
if (-not $p.HasExited) { 'STILLRUNNING'; Status; exit 1 }
'APPQUIT'
