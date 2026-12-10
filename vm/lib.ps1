# Helpers for tests in the VM. Load with:  iex (irm http://20.20.20.1:5390/file/vm/lib.ps1)
$global:MB = 'http://20.20.20.1:5390'
$global:MBDir = 'C:\MetaballsTest'

# Fetch the freshly built exe to a local folder (the shared folder serves stale data).
function Get-Metaballs {
  New-Item -ItemType Directory -Force $MBDir | Out-Null
  Invoke-WebRequest -UseBasicParsing "$MB/file/engine/target/x86_64-pc-windows-gnu/release/metaballs.exe" -OutFile "$MBDir\metaballs.exe"
  "{0} bytes" -f (Get-Item "$MBDir\metaballs.exe").Length
}

# Screenshot of the whole desktop, uploaded to vm/out/<name>.png on the host.
function Send-Screenshot([string]$name, [double]$scale = 0.5) {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  # PowerShell is not DPI aware, so ask the display driver for the real size.
  $v = Get-CimInstance Win32_VideoController | ? CurrentHorizontalResolution | sort CurrentHorizontalResolution -Descending | select -First 1
  $b = New-Object System.Drawing.Rectangle 0, 0, $v.CurrentHorizontalResolution, $v.CurrentVerticalResolution
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen(0, 0, 0, 0, $bmp.Size)
  $w = [int]($b.Width * $scale); $h = [int]($b.Height * $scale)
  $small = New-Object System.Drawing.Bitmap $bmp, $w, $h
  $ms = New-Object System.IO.MemoryStream
  $small.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
  Invoke-WebRequest -UseBasicParsing -Method Post -Body $ms.ToArray() "$MB/put/$name.png" | Out-Null
  $g.Dispose(); $bmp.Dispose(); $small.Dispose()
  "$name.png ${w}x${h}"
}

function Get-MetaballsStatus {
  $d = "$env:APPDATA\Metaballs"
  if (Test-Path "$d\metaballs.log") { Get-Content "$d\metaballs.log" }
  if (Test-Path "$d\status.json") { Get-Content "$d\status.json" }
  Get-Process metaballs -ErrorAction SilentlyContinue | % { "pid $($_.Id) cpu $([math]::Round($_.CPU,1))s mem $([int]($_.WorkingSet64/1MB)) MB" }
}
