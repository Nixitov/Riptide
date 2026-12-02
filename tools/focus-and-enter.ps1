# Focuses the running game window, presses Enter, and verifies it reached the
# world by reading the run log. One game at a time: -Lock takes tools\game.lock.
#
# MEASURED BEHAVIOUR, 2026-12-02: the presses DO work with nobody at the keyboard.
# The trap was focus, not input. Windows refuses SetForegroundWindow from a process
# that is not already foreground, and a window can be foreground with no keyboard
# focus - either way every key goes nowhere, which looks exactly like a game that
# ignores synthetic input. What works: attach input to the FOREGROUND thread (not
# the target's) and call SetForegroundWindow inside that attachment, then send each
# key three ways - keybd_event, SendInput with a scan code, and PostMessage of
# WM_KEYDOWN. Verified by a run that reached the world unattended after four runs
# had failed on one method each; do not "simplify" this back to a single path.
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
  [DllImport("user32.dll", SetLastError = true)] public static extern uint SendInput(uint n, INPUT[] p, int cb);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }  /// Some titles read raw input and ignore injected device input entirely, but still
  /// pump their window messages. Posting WM_KEYDOWN/WM_KEYUP to the window costs
  /// nothing and covers that case; duplicates at a title screen are harmless.
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static void PostKey(IntPtr h, int vk) {
    PostMessage(h, 0x0100, (IntPtr)vk, (IntPtr)0x001C0001);
    System.Threading.Thread.Sleep(60);
    PostMessage(h, 0x0101, (IntPtr)vk, unchecked((IntPtr)(int)0xC01C0001));
  }
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, UIntPtr e);
  /// A window can be foreground and still not have keyboard focus (a child or a
  /// focused-control change). One click at the client centre settles both, and on
  /// a title screen a click is a "press" of its own.
  public static void ClickCenter(IntPtr h) {
    RECT r; GetClientRect(h, out r);
    POINT p; p.X = (r.R - r.L) / 2; p.Y = (r.B - r.T) / 2;
    ClientToScreen(h, ref p);
    SetCursorPos(p.X, p.Y);
    System.Threading.Thread.Sleep(150);
    mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
    System.Threading.Thread.Sleep(60);
    mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    System.Threading.Thread.Sleep(150);
  }
  [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
  // 40 bytes on x64: the type dword, four bytes of padding, then the 32-byte union.
  [StructLayout(LayoutKind.Explicit, Size = 40)] public struct INPUT { [FieldOffset(0)] public uint type; [FieldOffset(8)] public KEYBDINPUT ki; }
  /// A game that reads raw input ignores keybd_event; SendInput goes through the
  /// same stack the keyboard driver uses, with a scan code (games read those).
  public static bool TapScan(ushort scan) {
    INPUT[] a = new INPUT[2];
    a[0].type = 1; a[0].ki.wVk = 0; a[0].ki.wScan = scan; a[0].ki.dwFlags = 0x0008;
    a[1].type = 1; a[1].ki.wVk = 0; a[1].ki.wScan = scan; a[1].ki.dwFlags = 0x0008 | 0x0002;
    if (SendInput(2, a, 40) != 2) {
      // Fall back to the old route rather than pressing nothing.
      keybd_event(scan == 0x1C ? (byte)0x0D : (byte)0x20, 0, 0, UIntPtr.Zero);
      System.Threading.Thread.Sleep(60);
      keybd_event(scan == 0x1C ? (byte)0x0D : (byte)0x20, 0, 2, UIntPtr.Zero);
      return false;
    }
    return true;
  }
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
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern bool SetFocus(IntPtr h);
  static readonly IntPtr TOPMOST = new IntPtr(-1);
  static readonly IntPtr NOTOPMOST = new IntPtr(-2);
  public static void Tap(byte vk) { keybd_event(vk, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(60); keybd_event(vk, 0, 2, UIntPtr.Zero); }
  /// Windows refuses a foreground change from a process that is not foreground and has
  /// received no input (SetForegroundWindow returns false, which is what we saw). The ALT
  /// tap is the documented unlock; attaching to the *target* thread is what moves focus;
  /// restore and topmost-first, because a covered or minimised window cannot take it.
  public static bool Force(IntPtr h) {
    Tap(0x12);
    ShowWindow(h, 9);
    SetWindowPos(h, TOPMOST, 0, 0, 0, 0, 0x0001 | 0x0002);
    SetWindowPos(h, NOTOPMOST, 0, 0, 0, 0, 0x0001 | 0x0002);
    BringWindowToTop(h);
    SetForegroundWindow(h);
    uint me = GetCurrentThreadId();
    // The recipe that worked before: attach to the FOREGROUND thread's input queue,
    // which is what lifts Windows' "you are not the foreground process" refusal.
    IntPtr fg = GetForegroundWindow();
    uint fpid; uint ft = fg == IntPtr.Zero ? 0u : GetWindowThreadProcessId(fg, out fpid);
    if (ft != 0 && ft != me) {
      AttachThreadInput(me, ft, true);
      SetForegroundWindow(h);
      AttachThreadInput(me, ft, false);
    }
    // And the target thread, for focus.
    uint tpid; uint target = GetWindowThreadProcessId(h, out tpid);
    if (target != 0 && target != me) {
      AttachThreadInput(me, target, true);
      SetFocus(h);
      AttachThreadInput(me, target, false);
    }
    System.Threading.Thread.Sleep(250);
    bool ok = GetForegroundWindow() == h;
    if (!ok) {
      Tap(0x12);
      SetForegroundWindow(h);
      System.Threading.Thread.Sleep(200);
      ok = GetForegroundWindow() == h;
    }
    return ok;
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
    # The game, not a test binary: cargo leaves `victory_shader-<hash>` processes around, and
    # matching the first `victory*` focused one of those, pressed into nothing, and looked exactly
    # like a title that ignores input. Newest real one wins, and one with a visible window.
    $p = Get-Process -ErrorAction SilentlyContinue | Where-Object {
        ($_.ProcessName -like 'victory*' -or $_.ProcessName -like 'game_scarlett*') -and
        $_.ProcessName -notlike 'victory_shader*' -and $_.ProcessName -notlike 'victory-*test*'
    } | Sort-Object StartTime -Descending | Select-Object -First 1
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
    [FZ]::ClickCenter($h)
    $null = [FZ]::TapScan(0x1C)
    [FZ]::Tap(0x0D)
    [FZ]::PostKey($h, 13)
    Start-Sleep -Seconds 2
    $null = [FZ]::TapScan(0x39)
    [FZ]::Tap(0x20)
    [FZ]::PostKey($h, 32)
    Start-Sleep -Seconds 2
    [FZ]::ClickCenter($h)
    $null = [FZ]::TapScan(0x1C)
    [FZ]::Tap(0x0D)
    [FZ]::PostKey($h, 13)
    for ($s = 0; $s -lt 20; $s++) {
        Start-Sleep -Seconds 1
        if (WorldDrawn) { Write-Output "WORLD REACHED (draws in the log)"; if ($lockStream) { $lockStream.Dispose(); Remove-Item $lockPath -Force -ErrorAction SilentlyContinue }; exit 0 }
    }
}
# The presses can land before the title has finished loading, and the world can
# appear a minute later. One last wait before calling it a failure: an exit 4
# that was really "loading" sends a maintainer to the keyboard for nothing.
for ($s = 0; $s -lt 90; $s++) {
    Start-Sleep -Seconds 1
    if (WorldDrawn) { Write-Output "WORLD REACHED (draws in the log, after the presses)"; if ($lockStream) { $lockStream.Dispose(); Remove-Item $lockPath -Force -ErrorAction SilentlyContinue }; exit 0 }
}
Write-Output "STILL IN MENU after $Presses presses: do not report numbers from this run"
if ($lockStream) { $lockStream.Dispose(); Remove-Item $lockPath -Force -ErrorAction SilentlyContinue }
exit 4
