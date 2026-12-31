# Rebuild all Windows assets with Windows PowerShell and System.Drawing.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$sizes = 16,20,24,28,32,36,40,48,56,64,72,80,96,128,256
$blue = [Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml('#007AFF'))
$cyan = [Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml('#42D6EE'))

function New-DiskFrame([int]$size) {
    # Snap the ring and hub to whole pixels, then supersample the curves.
    $ring = [Math]::Round($size / 6)
    $hub = [Math]::Round($size / 6)
    $disc = $size - 2 * $ring
    $source = [Drawing.Bitmap]::new(8 * $size, 8 * $size)
    $frame = [Drawing.Bitmap]::new($size, $size)
    $g = [Drawing.Graphics]::FromImage($source)
    $output = [Drawing.Graphics]::FromImage($frame)
    $stream = [IO.MemoryStream]::new()
    try {
        $g.ScaleTransform(8, 8)
        $g.SmoothingMode = 'AntiAlias'
        $g.FillEllipse($blue, 0, 0, $size, $size)
        $g.FillEllipse([Drawing.Brushes]::White, $ring, $ring, $disc, $disc)
        $g.FillPie($cyan, $ring, $ring, $disc, $disc, -90, 126)
        $start = $size / 2 - $hub
        $g.FillEllipse($blue, $start, $start, 2 * $hub, 2 * $hub)
        $output.InterpolationMode = 'HighQualityBicubic'
        $output.PixelOffsetMode = 'Half'
        $output.DrawImage($source, 0, 0, $size, $size)
        $frame.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
        return ,$stream.ToArray()
    } finally {
        $stream.Dispose()
        $output.Dispose()
        $g.Dispose()
        $frame.Dispose()
        $source.Dispose()
    }
}

$frames = @{}
$writer = [IO.BinaryWriter]::new([IO.File]::Create("$PSScriptRoot/icon.ico"))
try {
    $writer.Write([byte[]](0,0,1,0,$sizes.Count,0))
    $offset = 6 + 16 * $sizes.Count
    foreach ($size in $sizes) {
        $frames[$size] = New-DiskFrame $size
        $dimension = $size % 256 # ICO encodes 256 as zero.
        $writer.Write([byte[]]($dimension,$dimension,0,0,1,0,32,0))
        $writer.Write([int]$frames[$size].Length)
        $writer.Write([int]$offset)
        $offset += $frames[$size].Length
    }
    foreach ($size in $sizes) { $writer.Write($frames[$size]) }
    [IO.File]::WriteAllBytes("$PSScriptRoot/icon.png", $frames[256])
    [IO.File]::WriteAllBytes("$PSScriptRoot/tray.png", $frames[32])
} finally {
    $writer.Dispose()
    $blue.Dispose()
    $cyan.Dispose()
}
