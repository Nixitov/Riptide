# Captures the game window to PNG files, so a picture claim has a picture behind it.
#   tools\capture-window.ps1 -OutDir C:\shots                 one frame, default window
#   tools\capture-window.ps1 -OutDir C:\shots -Count 20 -EverySeconds 30
#   tools\capture-window.ps1 -OutDir C:\shots -Process 'game_scarlett*'
#
# It captures the screen region the window occupies, so the window must be in
# front: bring it up first (tools\focus-and-enter.ps1 does), and do not occlude it.
# Exit codes: 0 saved, 2 no window, 3 could not save.
param(
    [Parameter(Mandatory = $true)][string]$OutDir,
    [string]$Process = 'victory*',
    [int]$Count = 1,
    [int]$EverySeconds = 0,
    [string]$Prefix = 'shot'
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class CW {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern IntPtr GetDC(IntPtr h);
  [DllImport("user32.dll")] public static extern int ReleaseDC(IntPtr h, IntPtr dc);
  [DllImport("gdi32.dll")] public static extern bool BitBlt(IntPtr d, int x, int y, int w, int h, IntPtr s, int sx, int sy, int rop);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  public static IntPtr Largest(uint pid) {
    IntPtr best = IntPtr.Zero; long area = 0;
    EnumWindows((h, l) => {
      uint q; GetWindowThreadProcessId(h, out q);
      if (q == pid && IsWindowVisible(h)) {
        RECT r; GetClientRect(h, out r);
        long a = (long)(r.R - r.L) * (r.B - r.T);
        if (a > area) { area = a; best = h; }
      }
      return true;
    }, IntPtr.Zero);
    return best;
  }
}
'@

function Save-Window([string]$path) {
    # Write-Host, not Write-Output: anything a PowerShell function writes becomes
    # part of its return value, and a returned line reads as success - which is how
    # four failed captures went unnoticed while the loop carried on.
    $p = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like $Process } | Select-Object -First 1
    if (-not $p) { Write-Host 'no game process'; return $false }
    $h = [CW]::Largest([uint32]$p.Id)
    if ($h -eq [IntPtr]::Zero) { Write-Host 'no visible window'; return $false }
    $r = New-Object CW+RECT
    $null = [CW]::GetClientRect($h, [ref]$r)
    $w = $r.R - $r.L; $ht = $r.B - $r.T
    if ($w -le 0 -or $ht -le 0) { Write-Host 'empty window'; return $false }
    $pt = New-Object CW+POINT
    $null = [CW]::ClientToScreen($h, [ref]$pt)
    $bmp = New-Object System.Drawing.Bitmap($w, $ht)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $src = [CW]::GetDC([IntPtr]::Zero)
    $dst = $g.GetHdc()
    $ok = [CW]::BitBlt($dst, 0, 0, $w, $ht, $src, $pt.X, $pt.Y, 0x00CC0020)
    $g.ReleaseHdc($dst)
    $null = [CW]::ReleaseDC([IntPtr]::Zero, $src)
    $g.Dispose()
    if (-not $ok) { $bmp.Dispose(); Write-Host 'BitBlt failed'; return $false }
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    Write-Host ("{0}  {1}x{2}" -f $path, $w, $ht)
    return $true
}

if (-not (Test-Path $OutDir)) { New-Item -ItemType Directory -Force -Path $OutDir | Out-Null }
$stamp = Get-Date -Format 'HHmmss'
for ($i = 1; $i -le $Count; $i++) {
    $path = Join-Path $OutDir ('{0}-{1}-{2:d2}.png' -f $Prefix, $stamp, $i)
    if (-not (Save-Window $path) -or -not (Test-Path $path)) { Write-Host ("could not save {0}" -f $path); exit 3 }
    if ($i -lt $Count -and $EverySeconds -gt 0) { Start-Sleep -Seconds $EverySeconds }
}
exit 0
