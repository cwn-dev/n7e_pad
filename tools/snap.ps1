param([string]$Exe, [string]$File, [string]$Out, [string]$Keys = "")
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class S {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("dwmapi")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
  [DllImport("user32")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int hh, uint f);
}
"@
$p = Start-Process $Exe -ArgumentList "`"$File`"" -PassThru
[void]$p.WaitForInputIdle(5000); Start-Sleep -Milliseconds 300; $p.Refresh()
$h = $p.MainWindowHandle
[void][S]::SetWindowPos($h, [IntPtr]::Zero, 100, 100, 820, 520, 0x4)
[void][S]::SetForegroundWindow($h); Start-Sleep -Milliseconds 300
if ($Keys) { [Windows.Forms.SendKeys]::SendWait($Keys); Start-Sleep -Milliseconds 400 }
$r = New-Object S+RECT; [void][S]::DwmGetWindowAttribute($h, 9, [ref]$r, 16)  # visible frame, without the invisible resize border
$bmp = New-Object Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
$g = [Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
$bmp.Save($Out); $g.Dispose(); $bmp.Dispose()
$p.Kill()
