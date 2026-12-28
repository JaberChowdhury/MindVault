# Full-desktop screenshot via System.Drawing (no extra tooling on
# windows-latest). Usage: windows-screenshot.ps1 -Path out.png
param([Parameter(Mandatory = $true)][string]$Path)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
$bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
$gfx = [System.Drawing.Graphics]::FromImage($bmp)
try {
    $gfx.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
} finally {
    $gfx.Dispose(); $bmp.Dispose()
}
Write-Host "Screenshot $($bounds.Width)x$($bounds.Height) -> $Path ($((Get-Item $Path).Length) bytes)"
