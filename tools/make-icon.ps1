<#
.SYNOPSIS
    Generates assets\icon.ico (multi-size 16/32/48/256).

.DESCRIPTION
    Draws a simple blue rounded square (#0067C0) with a white letter "T"
    using System.Drawing at each size, encodes each rendering as PNG and
    packs the PNGs into a single .ico file (Vista-and-later ICO format).
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName System.Drawing

$repoRoot = Split-Path -Parent $PSScriptRoot
$assetsDir = Join-Path $repoRoot 'assets'
$outPath = Join-Path $assetsDir 'icon.ico'

if (-not (Test-Path -LiteralPath $assetsDir)) {
    New-Item -ItemType Directory -Path $assetsDir -Force | Out-Null
}

$blue = [System.Drawing.Color]::FromArgb(0, 103, 192)   # #0067C0
$white = [System.Drawing.Color]::White
$sizes = @(16, 32, 48, 256)

function New-RoundedRectanglePath {
    param(
        [System.Drawing.RectangleF]$Rect,
        [float]$Radius
    )
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $diameter = $Radius * 2
    $arcRect = New-Object System.Drawing.RectangleF($Rect.X, $Rect.Y, $diameter, $diameter)
    $path.AddArc($arcRect, 180, 90)

    $arcRect = New-Object System.Drawing.RectangleF(
        ($Rect.Right - $diameter), $Rect.Y, $diameter, $diameter)
    $path.AddArc($arcRect, 270, 90)

    $arcRect = New-Object System.Drawing.RectangleF(
        ($Rect.Right - $diameter), ($Rect.Bottom - $diameter), $diameter, $diameter)
    $path.AddArc($arcRect, 0, 90)

    $arcRect = New-Object System.Drawing.RectangleF(
        $Rect.X, ($Rect.Bottom - $diameter), $diameter, $diameter)
    $path.AddArc($arcRect, 90, 90)

    $path.CloseFigure()
    return $path
}

$pngImages = @()

foreach ($size in $sizes) {
    $bitmap = New-Object System.Drawing.Bitmap($size, $size)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $graphics.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
        $graphics.Clear([System.Drawing.Color]::Transparent)

        $rect = New-Object System.Drawing.RectangleF(0, 0, $size, $size)
        $radius = [Math]::Max(2.0, $size * 0.18)
        $path = New-RoundedRectanglePath -Rect $rect -Radius ([float]$radius)
        $blueBrush = New-Object System.Drawing.SolidBrush($blue)
        try {
            $graphics.FillPath($blueBrush, $path)
        }
        finally {
            $blueBrush.Dispose()
            $path.Dispose()
        }

        $fontSize = [float]($size * 0.62)
        $font = New-Object System.Drawing.Font(
            'Segoe UI', $fontSize,
            [System.Drawing.FontStyle]::Bold,
            [System.Drawing.GraphicsUnit]::Pixel)
        $whiteBrush = New-Object System.Drawing.SolidBrush($white)
        $format = New-Object System.Drawing.StringFormat
        try {
            $format.Alignment = [System.Drawing.StringAlignment]::Center
            $format.LineAlignment = [System.Drawing.StringAlignment]::Center
            $format.Trimming = [System.Drawing.StringTrimming]::None
            $format.FormatFlags = [System.Drawing.StringFormatFlags]::NoWrap
            $graphics.DrawString('T', $font, $whiteBrush, $rect, $format)
        }
        finally {
            $format.Dispose()
            $whiteBrush.Dispose()
            $font.Dispose()
        }
    }
    finally {
        $graphics.Dispose()
    }

    $stream = New-Object System.IO.MemoryStream
    try {
        $bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
        $pngImages += , $stream.ToArray()
    }
    finally {
        $stream.Dispose()
        $bitmap.Dispose()
    }
}

# Pack the PNGs into an ICO file.
$icoStream = New-Object System.IO.MemoryStream
$writer = New-Object System.IO.BinaryWriter($icoStream)
try {
    $writer.Write([uint16]0)                 # Reserved
    $writer.Write([uint16]1)                 # Type: 1 = icon
    $writer.Write([uint16]$sizes.Count)      # Image count

    $offset = 6 + (16 * $sizes.Count)        # Header + entries
    for ($i = 0; $i -lt $sizes.Count; $i++) {
        $size = $sizes[$i]
        $dimByte = [byte]0                   # 0 means 256
        if ($size -lt 256) { $dimByte = [byte]$size }
        $writer.Write($dimByte)              # Width
        $writer.Write($dimByte)              # Height
        $writer.Write([byte]0)               # Colour count
        $writer.Write([byte]0)               # Reserved
        $writer.Write([uint16]1)             # Colour planes
        $writer.Write([uint16]32)            # Bits per pixel
        $writer.Write([uint32]$pngImages[$i].Length)
        $writer.Write([uint32]$offset)
        $offset += $pngImages[$i].Length
    }

    for ($i = 0; $i -lt $sizes.Count; $i++) {
        $writer.Write($pngImages[$i])
    }
    $writer.Flush()
    [System.IO.File]::WriteAllBytes($outPath, $icoStream.ToArray())
}
finally {
    $writer.Dispose()
    $icoStream.Dispose()
}

Write-Host "Icon written: $outPath"
