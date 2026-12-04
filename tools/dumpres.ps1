Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class R {
  [DllImport("kernel32", CharSet=CharSet.Unicode)] public static extern IntPtr LoadLibraryExW(string f, IntPtr h, uint fl);
  [DllImport("user32", CharSet=CharSet.Unicode)] public static extern int LoadStringW(IntPtr h, uint id, StringBuilder b, int n);
  [DllImport("user32", CharSet=CharSet.Unicode)] public static extern IntPtr LoadMenuW(IntPtr h, IntPtr id);
  [DllImport("user32", CharSet=CharSet.Unicode)] public static extern IntPtr LoadAcceleratorsW(IntPtr h, IntPtr id);
  [DllImport("user32")] public static extern int CopyAcceleratorTableW(IntPtr h, [Out] ACCEL[] a, int n);
  [StructLayout(LayoutKind.Sequential)] public struct ACCEL { public byte fVirt; public ushort key; public ushort cmd; }
  [DllImport("user32")] public static extern int GetMenuItemCount(IntPtr m);
  [DllImport("user32")] public static extern uint GetMenuItemID(IntPtr m, int i);
  [DllImport("user32")] public static extern IntPtr GetSubMenu(IntPtr m, int i);
  [DllImport("user32", CharSet=CharSet.Unicode)] public static extern int GetMenuStringW(IntPtr m, uint i, StringBuilder b, int n, uint f);
  public static void Menu(IntPtr m, string ind) {
    int c = GetMenuItemCount(m);
    for (int i=0;i<c;i++){ var b=new StringBuilder(256); GetMenuStringW(m,(uint)i,b,256,0x400);
      IntPtr s=GetSubMenu(m,i); Console.WriteLine(ind + (s!=IntPtr.Zero? "[popup] ":"["+GetMenuItemID(m,i)+"] ") + b);
      if (s!=IntPtr.Zero) Menu(s, ind+"  "); }
  }
}
"@
$h=[R]::LoadLibraryExW("C:\Windows\System32\notepad.exe",[IntPtr]::Zero,0x22)
"== STRINGS"
for($i=0;$i -lt 2000;$i++){ $b=New-Object Text.StringBuilder 2048; if([R]::LoadStringW($h,$i,$b,2048) -gt 0){ "$i`t$($b.ToString() -replace "`r?`n",'\n')" } }
foreach($id in 1..5){ $m=[R]::LoadMenuW($h,[IntPtr]$id); if($m -ne [IntPtr]::Zero){ "== MENU $id"; [R]::Menu($m,"") } }
foreach($id in 1..5){ $a=[R]::LoadAcceleratorsW($h,[IntPtr]$id); if($a -ne [IntPtr]::Zero){ "== ACCEL $id"; $n=[R]::CopyAcceleratorTableW($a,$null,0); $arr=New-Object 'R+ACCEL[]' $n; [void][R]::CopyAcceleratorTableW($a,$arr,$n); $arr | % { "fVirt=$($_.fVirt) key=$($_.key) cmd=$($_.cmd)" } } }
