# Focuses the running game window, presses Enter, and verifies it reached the
# world by reading the run log. One game at a time: -Lock takes tools\game.lock.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\focus-and-enter.ps1 -Lock
#
# Exit codes: 0 = world reached, 2 = no process, 3 = no window, 4 = still in the
# menu after the presses, 5 = another run holds the lock.
param(
    [int]$Presses = 4,
    [int]$TimeoutSeconds = 180,
    # The window is what takes the time on a cold build: the title compiles
    # pipelines before it shows one, and a window that is not there yet is not
    # a failed run. Separate budget, so waiting for the process cannot eat it.
    [int]$WindowSeconds = 240,
    [switch]$Lock
)

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$lockPath = Join-Path $here 'game.lock'
$lockStream = $null
if ($Lock) {
    for ($try = 0; $try -lt 2 -and -not $lockStream; $try++) {
        try { $lockStream = [IO.File]::Open($lockPath, 'CreateNew', 'Write', 'None') }
        catch {
            if ((Test-Path $lockPath) -and (((Get-Date) - (Get-Item $lockPath).LastWriteTime).TotalMinutes -gt 45)) {
                Remove-Item $lockPath -Force -ErrorAction SilentlyContinue
            } else {
                Write-Output "another run holds $lockPath; wait, do not launch a second game"
                exit 5
            }
        }
    }
    if ($lockStream) { $lockStream.Write([Text.Encoding]::ASCII.GetBytes("$PID $(Get-Date -Format o)"), 0, 20) }
}

Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class FZ {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool f);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static IntPtr Best(uint pid) {
    IntPtr best = IntPtr.Zero; long area = 0;
    EnumWindows((h, l) => {
      uint q; GetWindowThreadProcessId(h, out q);
      if (q == pid && IsWindowVisible(h) && GetWindowTextLength(h) > 0) {
        RECT r; GetClientRect(h, out r);
        long a = (long)(r.R - r.L) * (r.B - r.T);
        if (a > area) { area = a; best = h; }
      }
      return true;
    }, IntPtr.Zero);
    return best;
  }
  public static void Tap(byte vk) { keybd_event(vk, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(60); keybd_event(vk, 0, 2, UIntPtr.Zero); }
  public static bool Force(IntPtr h) {
    // The ALT tap is the documented way to make Windows allow a foreground change.
    Tap(0x12);
    ShowWindow(h, 5); BringWindowToTop(h); SetForegroundWindow(h);
    IntPtr fg = GetForegroundWindow();
    uint fpid; uint ft = fg == IntPtr.Zero ? 0u : GetWindowThreadProcessId(fg, out fpid);
    uint me = GetCurrentThreadId();
    if (ft != 0 && ft != me) {
      AttachThreadInput(me, ft, true);
      SetForegroundWindow(h);
      AttachThreadInput(me, ft, false);
    }
    System.Threading.Thread.Sleep(200);
    return GetForegroundWindow() == h;
  }
}
'@

$logsDir = Join-Path $env:LOCALAPPDATA 'victory\logs'
# Logs that already exist before the launch must not count as this run's.
$before = @{}
Get-ChildItem $logsDir -Filter 'riptide-*.log' -ErrorAction SilentlyContinue | ForEach-Object { $before[$_.Name] = $true }
$deadline = (Get-Date).AddSeconds($TimeoutSeconds)
$p = $null
while (-not $p -and (Get-Date) -lt $deadline) {
    $p = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like 'victory*' -or $_.ProcessName -like 'game_scarlett*' } | Select-Object -First 1
    if (-not $p) { Start-Sleep -Seconds 2 }
}
if (-not $p) { Write-Output "no victory/game process within $TimeoutSeconds s"; if ($lockStream) { $lockStream.Dispose(); Remove-Item $lockPath -Force -ErrorAction SilentlyContinue }; exit 2 }

$h = [IntPtr]::Zero
# Its own deadline: a cold build shows no window for minutes, and that is not a
# failure to report - it is the title compiling. The process deadline above
# must not spend it.
$windowDeadline = (Get-Date).AddSeconds($WindowSeconds)
while ($h -eq [IntPtr]::Zero -and (Get-Date) -lt $windowDeadline) {
    $h = [FZ]::Best([uint32]$p.Id)
    if ($h -eq [IntPtr]::Zero) { Start-Sleep -Seconds 2 }
}
if ($h -eq [IntPtr]::Zero) {
    $compiling = (Get-ChildItem $logsDir -Filter 'riptide-*.log' -ErrorAction SilentlyContinue |
        Where-Object { -not $before.ContainsKey($_.Name) } | Sort-Object LastWriteTime | Select-Object -Last 1 |
        ForEach-Object { (Get-Content $_.FullName -Tail 40 -ErrorAction SilentlyContinue) -match 'shader translated' } | Where-Object { $_ } | Measure-Object).Count
    Write-Output "no visible window for $($p.ProcessName) in $WindowSeconds s (still translating shaders: $compiling)"
    if ($lockStream) { $lockStream.Dispose(); Remove-Item $lockPath -Force -ErrorAction SilentlyContinue }; exit 3
}

function WorldDrawn {
    $log = Get-ChildItem $logsDir -Filter 'riptide-*.log' -ErrorAction SilentlyContinue |
        Where-Object { -not $before.ContainsKey($_.Name) } |
        Sort-Object LastWriteTime | Select-Object -Last 1
    if (-not $log) { return $false }
    $tail = Get-Content $log.FullName -Tail 80 -ErrorAction SilentlyContinue
    foreach ($line in $tail) {
        if ($line -match '(\d+) draws/frame' -and [int]$Matches[1] -gt 1000) { return $true }
    }
    return $false
}

for ($i = 0; $i -lt $Presses; $i++) {
    # A focus change can be refused (another window just took it); retry the
    # ALT trick instead of spending a press round on a window we never had.
    $fg = $false
    for ($try = 0; $try -lt 6 -and -not $fg; $try++) {
        if ($try -gt 0) { Start-Sleep -Seconds 2 }
        $h = [FZ]::Best([uint32]$p.Id)
        if ($h -eq [IntPtr]::Zero) { continue }
        $fg = [FZ]::Force($h)
    }
    Write-Output "press round $($i + 1): foreground=$fg window=$h"
    if (-not $fg) { continue }
    # The intro goes: Enter (start), then the "press A/Enter to play" prompt a
    # little later; a Space also dismisses it. Send all three before waiting.
    [FZ]::Tap(0x0D)
    Start-Sleep -Seconds 2
    [FZ]::Tap(0x20)
    Start-Sleep -Seconds 2
    [FZ]::Tap(0x0D)
    for ($s = 0; $s -lt 20; $s++) {
        Start-Sleep -Seconds 1
        if (WorldDrawn) { Write-Output "WORLD REACHED (draws in the log)"; if ($lockStream) { $lockStream.Dispose(); Remove-Item $lockPath -Force -ErrorAction SilentlyContinue }; exit 0 }
    }
}
Write-Output "STILL IN MENU after $Presses presses: do not report numbers from this run"
if ($lockStream) { $lockStream.Dispose(); Remove-Item $lockPath -Force -ErrorAction SilentlyContinue }
exit 4
