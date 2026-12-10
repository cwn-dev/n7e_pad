<#
.SYNOPSIS
Retakes the README screenshots in docs/screenshots.

.DESCRIPTION
Opens a sample file in n7e_pad three times (main window, Edit menu, Replace
dialog) and captures each window twice, over a white and then a black backdrop.
The pair gives every pixel's alpha, so the PNGs keep the real Windows 10 window
shadow on a transparent background and look right on light and dark pages.

The app runs with its own settings key, so the real preferences are not
touched. It is driven with window messages, except for one mouse click that
opens the Edit menu (the pointer is put back afterwards), so leave the mouse
alone for the few seconds it takes.

Captures are taken at the main display's scale. -Scale switches the display to
that scale (125, 150, 175...) for the run and puts it back afterwards; this
changes the desktop for everything else too while it runs. The README shows the
images at half their pixel size, so take them at 175% or more (175% is the
most a 1609x1121 display offers) for sharp text on 2x screens.

Each shot is an entry in $shots below: a name (the PNG's), the frame size in
96-DPI pixels, the plugins it runs with (copied beside a copy of the exe from
the exe's folder, so build them first) and a Setup block that drives the app
into the state to capture. -Only takes just the shots named. HOME points at a
temporary folder, so files.dll neither reads nor writes the real session.

.EXAMPLE
tools/screenshots.ps1 -Scale 175
.EXAMPLE
tools/screenshots.ps1 -Scale 175 -Only main,find
#>
param(
    [string]$Exe = "$env:TEMP\n7e_pad-target\release\n7e_pad.exe",
    [string]$OutDir = (Join-Path $PSScriptRoot '..\docs\screenshots'),
    [int]$Scale = 0,
    [string[]]$Only = @()
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type -ReferencedAssemblies System.Drawing, System.Windows.Forms -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Forms;

public static class Win {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] struct GUITHREADINFO {
        public int cbSize, flags;
        public IntPtr hwndActive, hwndFocus, hwndCapture, hwndMenuOwner, hwndMoveSize, hwndCaret;
        public RECT rcCaret;
    }
    [DllImport("user32")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
    [DllImport("user32")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("dwmapi")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
    [DllImport("dwmapi")] public static extern int DwmFlush();
    [DllImport("user32")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint f);
    [DllImport("user32")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, string l);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, StringBuilder l);
    [DllImport("user32")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
    [DllImport("user32")] static extern IntPtr GetMenu(IntPtr h);
    [DllImport("user32")] static extern bool GetMenuItemRect(IntPtr h, IntPtr m, uint i, out RECT r);
    [DllImport("user32")] static extern bool GetGUIThreadInfo(uint tid, ref GUITHREADINFO g);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32")] static extern IntPtr GetWindow(IntPtr h, uint cmd);
    [DllImport("user32")] static extern IntPtr WindowFromPoint(POINT p);
    [DllImport("user32")] static extern IntPtr GetAncestor(IntPtr h, uint flags);
    [DllImport("user32")] static extern bool GetCursorPos(out POINT p);
    [DllImport("user32")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32")] static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);

    public static Point Cursor {
        get { POINT p; GetCursorPos(out p); return new Point(p.X, p.Y); }
        set { SetCursorPos(value.X, value.Y); }
    }

    // A real left click, but only if it would land on `target`.
    public static void Click(IntPtr target, Point p) {
        IntPtr under = GetAncestor(WindowFromPoint(new POINT { X = p.X, Y = p.Y }), 2 /* GA_ROOT */);
        if (under != target) throw new Exception("Another window covers the point to click");
        SetCursorPos(p.X, p.Y);
        mouse_event(2 /* LEFTDOWN */, 0, 0, 0, UIntPtr.Zero);
        mouse_event(4 /* LEFTUP */, 0, 0, 0, UIntPtr.Zero);
    }

    // The visible frame, without the invisible resize borders.
    public static Rectangle Frame(IntPtr h) {
        RECT r;
        DwmGetWindowAttribute(h, 9 /* DWMWA_EXTENDED_FRAME_BOUNDS */, out r, 16);
        return Rectangle.FromLTRB(r.L, r.T, r.R, r.B);
    }

    // Moves and sizes a window so that its visible frame is exactly r.
    public static void PlaceFrame(IntPtr h, Rectangle r) {
        const uint NoZorderNoActivate = 0x14;
        SetWindowPos(h, IntPtr.Zero, r.X, r.Y, r.Width, r.Height, NoZorderNoActivate);
        RECT w;
        GetWindowRect(h, out w);
        Rectangle f = Frame(h);
        int l = f.Left - w.L, t = f.Top - w.T, rt = w.R - f.Right, b = w.B - f.Bottom;
        SetWindowPos(h, IntPtr.Zero, r.X - l, r.Y - t, r.Width + l + rt, r.Height + t + b, NoZorderNoActivate);
    }

    public static Point MenuBarItemCenter(IntPtr h, uint index) {
        RECT r;
        GetMenuItemRect(h, GetMenu(h), index, out r);
        return new Point((r.L + r.R) / 2, (r.T + r.B) / 2);
    }

    // Screen position of character `index` of an edit control (EM_POSFROMCHAR).
    public static Point CharPos(IntPtr edit, int index) {
        long v = SendMessage(edit, 0xD6, (IntPtr)index, IntPtr.Zero).ToInt64();
        var p = new POINT { X = (short)(v & 0xFFFF), Y = (short)((v >> 16) & 0xFFFF) };
        ClientToScreen(edit, ref p);
        return new Point(p.X, p.Y);
    }

    public static string Text(IntPtr h) {
        var sb = new StringBuilder(256);
        SendMessage(h, 0x0D /* WM_GETTEXT */, (IntPtr)sb.Capacity, sb);
        return sb.ToString();
    }

    // A visible dialog (#32770) owned by `owner`, or zero.
    public static IntPtr OwnedDialog(IntPtr owner) {
        IntPtr h = IntPtr.Zero;
        while ((h = FindWindowEx(IntPtr.Zero, h, "#32770", null)) != IntPtr.Zero)
            if (IsWindowVisible(h) && GetWindow(h, 4 /* GW_OWNER */) == owner) return h;
        return IntPtr.Zero;
    }

    public static IntPtr ChildWithText(IntPtr parent, string cls, string text) {
        IntPtr h = IntPtr.Zero;
        while ((h = FindWindowEx(parent, h, cls, null)) != IntPtr.Zero)
            if (Text(h).Replace("&", "") == text) return h;
        return IntPtr.Zero;
    }

    public static Bitmap Grab(Rectangle r) {
        var b = new Bitmap(r.Width, r.Height, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(b)) g.CopyFromScreen(r.Location, Point.Empty, r.Size);
        return b;
    }

    // Whether the caret of the window's thread is currently drawn: it blinks,
    // and inverts the white background when it is.
    public static bool CaretShown(IntPtr hwnd) {
        uint pid, tid = GetWindowThreadProcessId(hwnd, out pid);
        var gi = new GUITHREADINFO();
        gi.cbSize = Marshal.SizeOf(gi);
        if (!GetGUIThreadInfo(tid, ref gi) || gi.hwndCaret == IntPtr.Zero) return false;
        var p = new POINT { X = gi.rcCaret.L, Y = gi.rcCaret.T };
        ClientToScreen(gi.hwndCaret, ref p);
        int w = Math.Max(1, gi.rcCaret.R - gi.rcCaret.L), h = Math.Max(1, gi.rcCaret.B - gi.rcCaret.T);
        using (var b = Grab(new Rectangle(p.X, p.Y, w, h))) {
            long sum = 0;
            for (int y = 0; y < h; y++)
                for (int x = 0; x < w; x++) { Color c = b.GetPixel(x, y); sum += c.R + c.G + c.B; }
            return sum < (long)w * h * 3 * 100;
        }
    }

    // Combines a capture over white and one over black: a pixel that is the
    // same in both is opaque, and the difference gives the alpha of one that
    // lets the backdrop through (shadow, translucent border). Pixels inside
    // `solid` are taken opaque from the white capture, so a caret that blinked
    // between the two captures can't leave a hole.
    public static Bitmap Matte(Bitmap white, Bitmap black, Rectangle solid) {
        int w = white.Width, h = white.Height;
        int[] pw = Pixels(white), pb = Pixels(black), po = new int[w * h];
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++) {
                int i = y * w + x, cw = pw[i], cb = pb[i];
                if (solid.Contains(x, y)) { po[i] = cw | unchecked((int)0xFF000000); continue; }
                int r = (cb >> 16) & 255, g = (cb >> 8) & 255, b = cb & 255;
                int diff = ((cw >> 16) & 255) - r + ((cw >> 8) & 255) - g + (cw & 255) - b;
                int a = Math.Min(255, 255 - (diff + 1) / 3);
                if (a <= 0) continue;
                po[i] = (a << 24) | (Unmultiply(r, a) << 16) | (Unmultiply(g, a) << 8) | Unmultiply(b, a);
            }
        var o = new Bitmap(w, h, PixelFormat.Format32bppArgb);
        var d = o.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.WriteOnly, PixelFormat.Format32bppArgb);
        Marshal.Copy(po, 0, d.Scan0, po.Length);
        o.UnlockBits(d);
        return o;
    }

    // Bounds of the pixels with at least `min` alpha.
    public static Rectangle Opaque(Bitmap bmp, int min) {
        int w = bmp.Width, h = bmp.Height, l = w, t = h, r = -1, b = -1;
        int[] p = Pixels(bmp);
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++)
                if (((p[y * w + x] >> 24) & 255) >= min) {
                    if (x < l) l = x; if (x > r) r = x; if (y < t) t = y; if (y > b) b = y;
                }
        return r < 0 ? Rectangle.Empty : Rectangle.FromLTRB(l, t, r + 1, b + 1);
    }

    static int Unmultiply(int c, int a) { return Math.Min(255, (c * 255 + a / 2) / a); }

    static int[] Pixels(Bitmap b) {
        var d = b.LockBits(new Rectangle(0, 0, b.Width, b.Height), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        var p = new int[b.Width * b.Height];
        Marshal.Copy(d.Scan0, p, 0, p.Length);
        b.UnlockBits(d);
        return p;
    }
}

// A borderless window that sits right behind the app, so that what shows
// through the shadow is known.
public class Backdrop : Form {
    public Backdrop() { FormBorderStyle = FormBorderStyle.None; ShowInTaskbar = false; BackColor = Color.White; }
    protected override bool ShowWithoutActivation { get { return true; } }
    protected override CreateParams CreateParams {
        get { var cp = base.CreateParams; cp.ExStyle |= 0x08000080; /* WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW */ return cp; }
    }
    public void PlaceBehind(IntPtr app, Rectangle r) {
        Win.SetWindowPos(Handle, app, r.X, r.Y, r.Width, r.Height, 0x10 /* SWP_NOACTIVATE */);
    }
    public void Fill(Color c) {
        BackColor = c;
        Refresh();
        Win.DwmFlush();
        Win.DwmFlush();
    }
}

// The main display's scale, through the undocumented DisplayConfig device-info
// types -3 (get) and -4 (set) that the Settings app uses. They count in the
// steps below, relative to the display's recommended scale.
public static class DisplayScale {
    [StructLayout(LayoutKind.Sequential)] struct LUID { public uint Lo; public int Hi; }
    [StructLayout(LayoutKind.Sequential)] struct PATH {
        public LUID sAdapter; public uint sId, sMode, sFlags;
        public LUID tAdapter; public uint tId, tMode, tech, rotation, scaling, rateNum, rateDen, scan; public int available; public uint tFlags;
        public uint flags;
    }
    [StructLayout(LayoutKind.Sequential, Size = 64)] struct MODE { public uint type, id; public LUID adapter; public uint width, height, format; public int x, y; }
    [StructLayout(LayoutKind.Sequential)] struct GET { public int type; public uint size; public LUID adapter; public uint id; public int min, cur, max; }
    [StructLayout(LayoutKind.Sequential)] struct SET { public int type; public uint size; public LUID adapter; public uint id; public int rel; }
    [DllImport("user32")] static extern int GetDisplayConfigBufferSizes(uint f, out uint np, out uint nm);
    [DllImport("user32")] static extern int QueryDisplayConfig(uint f, ref uint np, [Out] PATH[] p, ref uint nm, [Out] MODE[] m, IntPtr t);
    [DllImport("user32")] static extern int DisplayConfigGetDeviceInfo(ref GET g);
    [DllImport("user32")] static extern int DisplayConfigSetDeviceInfo(ref SET s);

    static readonly int[] Steps = { 100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500 };

    static PATH MainPath() {
        uint np, nm;
        GetDisplayConfigBufferSizes(2 /* QDC_ONLY_ACTIVE_PATHS */, out np, out nm);
        var p = new PATH[np];
        var m = new MODE[nm];
        if (QueryDisplayConfig(2, ref np, p, ref nm, m, IntPtr.Zero) != 0) throw new Exception("QueryDisplayConfig failed");
        for (int i = 0; i < np; i++) {
            uint k = p[i].sMode;
            if (k < nm && m[k].type == 1 /* source */ && m[k].x == 0 && m[k].y == 0) return p[i];
        }
        return p[0];
    }

    static GET Query(out PATH p) {
        p = MainPath();
        var g = new GET { type = -3, size = (uint)Marshal.SizeOf(typeof(GET)), adapter = p.sAdapter, id = p.sId };
        int e = DisplayConfigGetDeviceInfo(ref g);
        if (e != 0) throw new Exception("Reading the display scale failed: error " + e);
        return g;
    }

    public static int Current { get { PATH p; GET g = Query(out p); return Steps[g.cur - g.min]; } }
    public static int Max { get { PATH p; GET g = Query(out p); return Steps[g.max - g.min]; } }

    public static void Set(int percent) {
        PATH p;
        GET g = Query(out p);
        int i = Array.IndexOf(Steps, percent), rel = i + g.min;
        if (i < 0 || rel > g.max) throw new Exception("This display offers " + Steps[0] + "% to " + Max + "%, in steps of 25");
        var s = new SET { type = -4, size = (uint)Marshal.SizeOf(typeof(SET)), adapter = p.sAdapter, id = p.sId, rel = rel };
        int e = DisplayConfigSetDeviceInfo(ref s);
        if (e != 0) throw new Exception("Setting the display scale failed: error " + e);
    }
}
'@

# Work in physical pixels whatever the scale.
[void][Win]::SetThreadDpiAwarenessContext([IntPtr]-4)   # DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2

$WM_SETTEXT = 0x0C; $WM_NEXTDLGCTL = 0x28; $WM_COMMAND = 0x111; $WM_CHANGEUISTATE = 0x127
$EM_SETSEL = 0xB1; $BM_SETCHECK = 0xF1
$HIDE_CUES = [IntPtr]0x30001   # UIS_SET, UISF_HIDEFOCUS | UISF_HIDEACCEL: no focus rectangles or access-key underlines
$Z = [IntPtr]::Zero

$text = (@(
    'To do'
    '-----'
    '1. Call the plumber about the kitchen tap'
    '2. Renew car insurance before the 12th'
    '3. Back up photos from the summer trip'
    '4. Finish chapter 7'
    ''
    'Meeting 3 Dec'
    '-------------'
    '- Budget review moved to Friday'
    '- Sam to send the updated figures'
    "- Caf$([char]0xE9) booking confirmed for the team lunch"
    '- Next sync: 10 Dec, 14:00'
) -join "`n") + "`n"
$plumber = $text.IndexOf('plumber')
$line4End = $text.IndexOf('12th') + 4
$line7 = $text.IndexOf("`n`nMeeting") + 1

# Window sizes are in 96-DPI pixels, for the frame without its shadow. All the
# images get the same shadow margins, so the two small ones line up in the README.
# Optional keys: Plugins (names of DLLs without .dll, e.g. @('files', 'lines')),
# Caret ($true to catch the caret while it is drawn).
$shots = @(
    @{ Name = 'main'; Width = 800; Height = 460; Caret = $true; Setup = {
        param($hwnd, $edit)
        [void][Win]::SendMessage($edit, $EM_SETSEL, [IntPtr]$line4End, [IntPtr]$line4End)
    } }
    @{ Name = 'edit-menu'; Width = 420; Height = 400; Setup = {
        param($hwnd, $edit)
        # With a selection, Cut, Copy and Delete are enabled.
        [void][Win]::SendMessage($edit, $EM_SETSEL, [IntPtr]$plumber, [IntPtr]($plumber + 7))
        # Opened with the mouse, the menu has no access-key underlines and no
        # item highlighted. (A posted WM_NCLBUTTONDOWN doesn't open it.)
        [Win]::Click($hwnd, [Win]::MenuBarItemCenter($hwnd, 1))
    } }
    @{ Name = 'find'; Width = 420; Height = 400; Setup = {
        param($hwnd, $edit)
        [void][Win]::SendMessage($edit, $EM_SETSEL, [IntPtr]$plumber, [IntPtr]($plumber + 7))
        [void][Win]::PostMessage($hwnd, $WM_COMMAND, [IntPtr]23, $Z)   # Replace...
        $dlg = $Z
        for ($i = 0; $i -lt 50 -and $dlg -eq $Z; $i++) { Start-Sleep -Milliseconds 100; $dlg = [Win]::OwnedDialog($hwnd) }
        if ($dlg -eq $Z) { throw 'The Replace dialog did not open' }
        [void][Win]::SendMessage([Win]::GetDlgItem($dlg, 0x481), $WM_SETTEXT, $Z, 'electrician')   # Replace with
        $wrap = [Win]::ChildWithText($dlg, 'Button', 'Wrap around')
        if ($wrap -eq $Z) { Write-Warning 'No Wrap around box in the Replace dialog' }
        [void][Win]::SendMessage($wrap, $BM_SETCHECK, [IntPtr]1, $Z)
        # Focus on Find Next, as after clicking it: no caret blinking in the dialog.
        [void][Win]::SendMessage($dlg, $WM_NEXTDLGCTL, [Win]::GetDlgItem($dlg, 1), [IntPtr]1)
        [void][Win]::SendMessage($dlg, $WM_CHANGEUISTATE, $HIDE_CUES, $Z)
        # Centre it below the to-do list, so the found word has its lines around it.
        $f = [Win]::Frame($hwnd); $d = [Win]::Frame($dlg)
        $y = [Win]::CharPos($edit, $line7).Y + [int](6 * [Win]::GetDpiForWindow($hwnd) / 96)
        [Win]::PlaceFrame($dlg, (New-Object Drawing.Rectangle ($f.X + [int](($f.Width - $d.Width) / 2)), $y, $d.Width, $d.Height))
    } }
)

# Captures one shot. Returns the image with its frame `Margin` pixels in from
# each edge, and how far the shadow reaches past the frame on each side.
function Get-Shot($shot, $backdrop) {
    $exePath = $Exe
    if ($shot.Plugins) {
        # A copy of the exe with just these plugins beside it.
        $inst = New-Item -ItemType Directory -Force (Join-Path $dir ($shot.Plugins -join '+'))
        $plugDir = New-Item -ItemType Directory -Force (Join-Path $inst 'plugins')
        Copy-Item $Exe $inst
        foreach ($name in $shot.Plugins) {
            $dll = Join-Path (Split-Path $Exe) "$name.dll"
            if (-not (Test-Path $dll)) { throw "$dll not found: build with cargo build --release first" }
            Copy-Item $dll $plugDir
        }
        $exePath = Join-Path $inst (Split-Path $Exe -Leaf)
    }
    $p = Start-Process $exePath -ArgumentList "`"$file`"" -PassThru
    $pointer = [Win]::Cursor
    try {
        [void]$p.WaitForInputIdle(5000)
        for ($i = 0; $i -lt 50 -and $p.MainWindowHandle -eq 0; $i++) { Start-Sleep -Milliseconds 100; $p.Refresh() }
        $hwnd = $p.MainWindowHandle
        if ($hwnd -eq 0) { throw 'n7e_pad did not open a window' }
        $edit = [Win]::GetDlgItem($hwnd, 15)
        $k = [Win]::GetDpiForWindow($hwnd) / 96
        $m = [int][Math]::Ceiling($Margin * $k)
        [Win]::PlaceFrame($hwnd, (New-Object Drawing.Rectangle ($m + 8), ($m + 8), ([int]($shot.Width * $k)), ([int]($shot.Height * $k))))
        $frame = [Win]::Frame($hwnd)
        [void][Win]::SetForegroundWindow($hwnd)
        [void][Win]::SendMessage($hwnd, $WM_CHANGEUISTATE, $HIDE_CUES, $Z)
        $canvas = [Drawing.Rectangle]::Inflate($frame, $m, $m)
        $backdrop.PlaceBehind($hwnd, $canvas)
        $backdrop.Fill([Drawing.Color]::White)
        & $shot.Setup $hwnd $edit
        Start-Sleep -Milliseconds 500
        if ([Win]::GetForegroundWindow() -ne $hwnd -and [Win]::OwnedDialog($hwnd) -eq $Z) { Write-Warning "$($shot.Name): n7e_pad is not the foreground window" }

        $backdrop.PlaceBehind($hwnd, $canvas)
        $backdrop.Fill([Drawing.Color]::Black)
        $black = [Win]::Grab($canvas)
        $backdrop.Fill([Drawing.Color]::White)
        if ($shot.Caret) {
            # Catch the caret while it is drawn.
            for ($i = 0; $i -lt 100 -and -not [Win]::CaretShown($hwnd); $i++) { Start-Sleep -Milliseconds 15 }
        }
        $white = [Win]::Grab($canvas)

        $solid = New-Object Drawing.Rectangle ($m + 4), ($m + 4), ($frame.Width - 8), ($frame.Height - 8)
        $img = [Win]::Matte($white, $black, $solid)
        $white.Dispose(); $black.Dispose()
        $box = [Win]::Opaque($img, 2)
        [pscustomobject]@{
            Name = $shot.Name; Image = $img; Margin = $m; Frame = $frame; Percent = [int]($k * 100)
            Left = $m - $box.Left; Top = $m - $box.Top; Right = $box.Right - $m - $frame.Width; Bottom = $box.Bottom - $m - $frame.Height
        }
    } finally {
        if (-not $p.HasExited) { $p.Kill(); $p.WaitForExit() }
        [Win]::Cursor = $pointer
    }
}

if (-not (Test-Path $Exe)) { throw "$Exe not found: build with cargo build --release first" }
# powershell -File passes "-Only a,b" as one string.
$Only = @($Only -split ',' | % { $_.Trim() } | ? { $_ })
if ($Only) {
    $unknown = $Only | ? { $_ -notin $shots.Name }
    if ($unknown) { throw "No shot called $($unknown -join ', '); the shots are $($shots.Name -join ', ')" }
    $shots = @($shots | ? { $_.Name -in $Only })
}
$OutDir = (New-Item -ItemType Directory -Force $OutDir).FullName
$dir = New-Item -ItemType Directory -Force (Join-Path $env:TEMP 'n7e_pad-screenshots')
$file = Join-Path $dir 'notes.txt'
[IO.File]::WriteAllText($file, $text, (New-Object Text.UTF8Encoding $false))
$key = 'n7e_pad_screenshots'
$oldKey = $env:N7E_PAD_SETTINGS_KEY
$env:N7E_PAD_SETTINGS_KEY = $key
$oldHome = $env:HOME
$env:HOME = $dir.FullName
$Margin = 40   # 96-DPI pixels of backdrop around the frame, room for the shadow
$oldScale = [DisplayScale]::Current
$backdrop = $null
$taken = @()
try {
    if ($Scale -and $Scale -ne $oldScale) {
        [DisplayScale]::Set($Scale)
        Start-Sleep -Seconds 3   # let the desktop and the taskbar redraw at the new scale
    }
    $backdrop = New-Object Backdrop
    $backdrop.Show()
    foreach ($shot in $shots) { $taken += Get-Shot $shot $backdrop }
} finally {
    if ($backdrop) { $backdrop.Close() }
    if ([DisplayScale]::Current -ne $oldScale) { [DisplayScale]::Set($oldScale) }
    $env:N7E_PAD_SETTINGS_KEY = $oldKey
    $env:HOME = $oldHome
    Remove-Item "HKCU:\Software\$key" -Recurse -ErrorAction SilentlyContinue
    Remove-Item $dir -Recurse -ErrorAction SilentlyContinue
}

# Crop to the widest shadow of any shot, the same on the left and the right so
# the window is centred.
$side = ($taken | % { $_.Left; $_.Right } | Measure-Object -Maximum).Maximum
$top = ($taken | % { $_.Top } | Measure-Object -Maximum).Maximum
$bottom = ($taken | % { $_.Bottom } | Measure-Object -Maximum).Maximum
foreach ($t in $taken) {
    # Even sizes, so that showing them at half size is an exact 2:1.
    $w = $t.Frame.Width + 2 * $side; $h = $t.Frame.Height + $top + $bottom
    $r = New-Object Drawing.Rectangle ($t.Margin - $side), ($t.Margin - $top), ($w + $w % 2), ($h + $h % 2)
    $img = $t.Image.Clone($r, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $img.Save((Join-Path $OutDir "$($t.Name).png"), [Drawing.Imaging.ImageFormat]::Png)
    "{0}.png: {1}x{2} at {3}%" -f $t.Name, $img.Width, $img.Height, $t.Percent
    $img.Dispose(); $t.Image.Dispose()
}