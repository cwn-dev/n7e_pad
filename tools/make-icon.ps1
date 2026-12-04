# Renders assets/n7e.ico (and assets/icon-512.png) from the same geometry as
# assets/icon.svg, using GDI+ so no extra tools are needed.
# Small sizes are pixel-snapped so the strokes stay crisp at 16-32 px.
#   powershell -ExecutionPolicy Bypass -File tools\make-icon.ps1
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
$root = Split-Path -Parent $PSScriptRoot
$assets = Join-Path $root 'assets'

function Render([int]$Size) {
    $k = $Size / 100.0
    $bmp = New-Object Drawing.Bitmap $Size, $Size, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'Half'
    $g.Clear([Drawing.Color]::Transparent)

    # Background: rounded square with a diagonal teal -> indigo gradient.
    $inset = if ($Size -le 32) { 0 } else { [math]::Round(4 * $k) }
    $side = $Size - 2 * $inset
    $d = 2 * [math]::Max(2.0, 0.24 * $side)
    $p = New-Object Drawing.Drawing2D.GraphicsPath
    $p.AddArc($inset, $inset, $d, $d, 180, 90)
    $p.AddArc($inset + $side - $d, $inset, $d, $d, 270, 90)
    $p.AddArc($inset + $side - $d, $inset + $side - $d, $d, $d, 0, 90)
    $p.AddArc($inset, $inset + $side - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    $br = New-Object Drawing.Drawing2D.LinearGradientBrush (New-Object Drawing.PointF -1, -1), (New-Object Drawing.PointF ($Size + 1), ($Size + 1)),
        ([Drawing.Color]::FromArgb(0x2D, 0xD4, 0xBF)), ([Drawing.Color]::FromArgb(0x4F, 0x46, 0xE5))
    $g.FillPath($br, $p)

    # Snap a stroke centre so both edges land on pixel boundaries.
    function SnapX([double]$x, [double]$w) { [math]::Round($x - $w / 2) + $w / 2 }

    # "n": stems at x=24 and x=54, baseline y=72, stem top y=32, arch centre y=50.
    $sw = [math]::Max(2, [math]::Round(12 * $k))
    $xl = SnapX (24 * $k) $sw
    $xr = SnapX (54 * $k) $sw
    $base = [math]::Round(72 * $k)
    $top = [math]::Round(32 * $k)
    $r = ($xr - $xl) / 2
    $cy = [math]::Round(50 * $k * 2) / 2
    $n = New-Object Drawing.Drawing2D.GraphicsPath
    $n.AddLine([single]$xl, [single]$base, [single]$xl, [single]$top)
    $n.StartFigure()
    $n.AddArc([single]$xl, [single]($cy - $r), [single](2 * $r), [single](2 * $r), 180, 180)
    $n.AddLine([single]$xr, [single]$cy, [single]$xr, [single]$base)
    $pen = New-Object Drawing.Pen ([Drawing.Color]::White), $sw
    $pen.LineJoin = 'Round'
    $g.DrawPath($pen, $n)

    # Text caret: x=76, y=22..80, thinner and slightly translucent.
    $cw = [math]::Max(1, [math]::Round(7 * $k))
    $xc = SnapX (76 * $k) $cw
    $cpen = New-Object Drawing.Pen ([Drawing.Color]::FromArgb(191, 255, 255, 255)), $cw
    $g.DrawLine($cpen, [single]$xc, [single][math]::Round(22 * $k), [single]$xc, [single][math]::Round(80 * $k))

    $g.Dispose()
    $ms = New-Object IO.MemoryStream
    $bmp.Save($ms, [Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    , $ms.ToArray()
}

$sizes = 16, 20, 24, 32, 40, 48, 64, 256
$pngs = foreach ($z in $sizes) { , (Render $z) }

# ICO container with PNG-compressed entries (supported since Windows Vista).
$ms = New-Object IO.MemoryStream
$w = New-Object IO.BinaryWriter $ms
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
$off = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $z = $sizes[$i] % 256
    $w.Write([byte]$z); $w.Write([byte]$z); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$pngs[$i].Length); $w.Write([uint32]$off)
    $off += $pngs[$i].Length
}
foreach ($b in $pngs) { $w.Write($b) }
$w.Flush()
[IO.File]::WriteAllBytes((Join-Path $assets 'n7e.ico'), $ms.ToArray())
[IO.File]::WriteAllBytes((Join-Path $assets 'icon-512.png'), (Render 512))
for ($i = 0; $i -lt $sizes.Count; $i++) {
    if ($env:ICON_DEBUG) { [IO.File]::WriteAllBytes((Join-Path $env:ICON_DEBUG "icon-$($sizes[$i]).png"), $pngs[$i]) }
}
"wrote n7e.ico ($($ms.Length) bytes) and icon-512.png"
