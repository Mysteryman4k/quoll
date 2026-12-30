# Draws assets/quoll.ico, each size on its own so that none has to be stretched:
#   powershell -File tools/icon.ps1 -Out assets/quoll.ico
param([string]$Out)
Add-Type -AssemblyName System.Drawing
$pngs = @()
foreach ($n in 16,20,24,28,32,36,40,48,56,64,72,96,128,256) {
  $b = New-Object Drawing.Bitmap $n, $n; $g = [Drawing.Graphics]::FromImage($b); $g.SmoothingMode = 'AntiAlias'; $g.ScaleTransform($n/256, $n/256)
  $p = New-Object Drawing.Drawing2D.GraphicsPath; $r = 112
  $p.AddArc(8,8,$r,$r,180,90); $p.AddArc(136,8,$r,$r,270,90); $p.AddArc(136,136,$r,$r,0,90); $p.AddArc(8,136,$r,$r,90,90); $p.CloseFigure()
  $g.FillPath((New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(166,74,42))), $p)
  $cream = [Drawing.Color]::FromArgb(250,246,238)
  $pen = New-Object Drawing.Pen $cream, 26; $g.DrawEllipse($pen, 62,58,126,126)
  $tail = New-Object Drawing.Pen $cream, 26; $tail.StartCap='Round'; $tail.EndCap='Round'; $g.DrawLine($tail, 154,152,198,198)
  if ($n -ge 32) { $s = New-Object Drawing.SolidBrush $cream; $g.FillEllipse($s,98,92,20,20); $g.FillEllipse($s,132,102,16,16); $g.FillEllipse($s,106,128,15,15) }
  $g.Dispose(); $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Png); $pngs += ,@($n, $m.ToArray())
}
$o = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter $o
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$pngs.Count); $at = 6 + 16*$pngs.Count
foreach ($x in $pngs) { $s = $x[0] % 256; $w.Write([byte]$s); $w.Write([byte]$s); $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$x[1].Length); $w.Write([uint32]$at); $at += $x[1].Length }
foreach ($x in $pngs) { $w.Write([byte[]]$x[1]) }
[IO.File]::WriteAllBytes($Out, $o.ToArray())
