param([string]$Exe, [string]$File, [int]$Runs = 15)
# Measures launch -> main window ready for input (WaitForInputIdle), then closes the window.
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W { [DllImport("user32")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l); }
"@
$times = @()
$title = ""
for ($i = 0; $i -lt $Runs; $i++) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $p = if ($File) { Start-Process $Exe -ArgumentList "`"$File`"" -PassThru } else { Start-Process $Exe -PassThru }
  [void]$p.WaitForInputIdle(10000)
  while ($p.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 10000) { Start-Sleep -Milliseconds 1; $p.Refresh() }
  $sw.Stop()
  $times += $sw.Elapsed.TotalMilliseconds
  $p.Refresh(); $title = $p.MainWindowTitle
  [void][W]::PostMessageW($p.MainWindowHandle, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
  if (-not $p.WaitForExit(3000)) { $p.Kill() }
}
$s = $times | Sort-Object
"{0,-12} median {1,7:N1} ms   min {2,7:N1} ms   title: {3}" -f (Split-Path $Exe -Leaf), $s[[int]($s.Count/2)], $s[0], $title
