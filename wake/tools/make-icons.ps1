# Draws the RigWake app icons into wake/app/icons. The PNGs are committed; run this
# again only to change the icon. Windows PowerShell 5.1 (System.Drawing).
#   powershell -File wake/tools/make-icons.ps1
Add-Type -AssemblyName System.Drawing

$out = Join-Path $PSScriptRoot '..\app\icons'
New-Item -ItemType Directory -Force $out | Out-Null

$bg = [System.Drawing.Color]::FromArgb(255, 15, 13, 10)        # oklch(0.16 0.006 75)
$light = [System.Drawing.Color]::FromArgb(255, 137, 236, 141)  # phosphor, oklch(0.86 0.16 145)
$track = [System.Drawing.Color]::FromArgb(255, 58, 54, 49)     # the ring's track
$surface = [System.Drawing.Color]::FromArgb(255, 33, 30, 26)   # the button, oklch(0.22 0.008 75)

# glyph: the share of the icon the power glyph's 24-unit box takes.
function Write-Icon([int]$size, [double]$glyph, [string]$name) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $g.Clear($bg)
        $c = $size / 2.0
        $u = $size * $glyph / 24.0

        # The button: a flat graphite disc (flat colors keep the PNG small).
        $disc = New-Object System.Drawing.SolidBrush $surface
        $r = 10.5 * $u
        $g.FillEllipse($disc, [single]($c - $r), [single]($c - $r), [single](2 * $r), [single](2 * $r))
        $disc.Dispose()

        # The ring.
        $ring = New-Object System.Drawing.Pen $track, ([single](0.6 * $u))
        $rr = 13.5 * $u
        $g.DrawEllipse($ring, [single]($c - $rr), [single]($c - $rr), [single](2 * $rr), [single](2 * $rr))
        $ring.Dispose()

        # The power glyph, as in index.html: an arc open at the top, and a line.
        $pen = New-Object System.Drawing.Pen $light, ([single](2.1 * $u))
        $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
        $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
        $ar = 7.5 * $u
        $ay = $c + 1 * $u
        $g.DrawArc($pen, [single]($c - $ar), [single]($ay - $ar), [single](2 * $ar), [single](2 * $ar), -53, 286)
        $g.DrawLine($pen, [single]$c, [single]($ay - 9.5 * $u), [single]$c, [single]($ay - 1.5 * $u))
        $pen.Dispose()

        $bmp.Save((Join-Path $out $name), [System.Drawing.Imaging.ImageFormat]::Png)
    }
    finally {
        $g.Dispose()
        $bmp.Dispose()
    }
}

Write-Icon 192 0.5 'icon-192.png'
Write-Icon 512 0.5 'icon-512.png'
# Maskable: Android may crop to a circle of 80%, so the glyph and ring sit well inside.
Write-Icon 512 0.4 'icon-maskable-512.png'
Get-ChildItem $out | ForEach-Object { '{0}  {1} bytes' -f $_.Name, $_.Length }
