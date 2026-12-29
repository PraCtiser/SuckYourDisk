Add-Type -AssemblyName System.Drawing
$b=[Drawing.Bitmap]::new(256,256)
$g=[Drawing.Graphics]::FromImage($b)
$g.SmoothingMode='AntiAlias'
function New-DiskBrush($hex){[Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml($hex))}
$blue=New-DiskBrush '#0867ef'
$g.FillEllipse($blue,4,4,248,248)
$g.FillEllipse([Drawing.Brushes]::White,27,27,202,202)
$g.FillPie((New-DiskBrush '#42d6ee'),35,35,186,186,-90,126)
$g.FillEllipse($blue,72,72,112,112)
$g.FillEllipse([Drawing.Brushes]::White,108,108,40,40)
$b.Save("$PSScriptRoot/icon.png",[Drawing.Imaging.ImageFormat]::Png)
$g.Dispose()
$b.Dispose()
$png=[IO.File]::ReadAllBytes("$PSScriptRoot/icon.png")
[byte[]]$header=0,0,1,0,1,0,0,0,0,0,1,0,32,0
[IO.File]::WriteAllBytes("$PSScriptRoot/icon.ico",($header+[BitConverter]::GetBytes($png.Length)+[BitConverter]::GetBytes(22)+$png))