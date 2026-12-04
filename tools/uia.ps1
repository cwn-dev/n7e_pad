param([string]$Exe, [string]$File)
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$p = Start-Process $Exe -ArgumentList "`"$File`"" -PassThru
[void]$p.WaitForInputIdle(5000); Start-Sleep -Milliseconds 300; $p.Refresh()
$root = [Windows.Automation.AutomationElement]::FromHandle($p.MainWindowHandle)
"title: " + $root.Current.Name
$all = $root.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
foreach ($e in $all) {
  $c = $e.Current
  if ($true) {
    $val = ""
    try { $vp = $e.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern); $val = $vp.Current.Value } catch {}
    "{0,-22} '{1}' {2}" -f $c.ControlType.ProgrammaticName, $c.Name, ($val -replace "`r","\r" -replace "`n","\n")
  }
}
$p.CloseMainWindow() | Out-Null; if (-not $p.WaitForExit(3000)) { $p.Kill() }

