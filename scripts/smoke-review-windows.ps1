[CmdletBinding()]
param([string]$Executable = '')
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$project = Split-Path $PSScriptRoot -Parent
if (-not $Executable) { $Executable = Join-Path $project 'target\release\scanpilot.exe' }
if (Get-Process -Name ScanPilot -ErrorAction SilentlyContinue) {
    throw 'Exit ScanPilot before running this isolated mouse-gesture test.'
}
$testDir = Join-Path "$env:LOCALAPPDATA\Temp\opencode" ("scanpilot-review-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $testDir | Out-Null
$config = Get-Content -LiteralPath (Join-Path $project 'config.default.toml') -Raw
$config = $config.Replace('start_minimized = true', 'start_minimized = false')
$config = $config.Replace('close_to_tray = true', 'close_to_tray = false')
$config = $config.Replace('setup_complete = false', 'setup_complete = true')
[IO.File]::WriteAllText((Join-Path $testDir 'config.toml'), $config, [Text.UTF8Encoding]::new($false))
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
public static class ReviewSmoke {
    public struct Rect { public int Left, Top, Right, Bottom; }
    public delegate bool EnumProc(IntPtr hwnd, IntPtr parameter);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc callback, IntPtr parameter);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int length);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
    public static IntPtr Find(uint expected) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h,p) => {
            uint owner; GetWindowThreadProcessId(h, out owner);
            var title = new StringBuilder(128); GetWindowText(h,title,128);
            if (owner == expected && title.ToString() == "ScanPilot") { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static Rect Bounds(IntPtr hwnd) { Rect rect; if (!GetWindowRect(hwnd,out rect)) throw new Exception("No bounds"); return rect; }
    public static void Drag(int x, int y, int dx, int dy) {
        SetCursorPos(x,y); Thread.Sleep(150);
        mouse_event(2,0,0,0,UIntPtr.Zero); Thread.Sleep(200);
        try {
            for (int step=1;step<=8;step++) { SetCursorPos(x+dx*step/8,y+dy*step/8); Thread.Sleep(70); }
        } finally { mouse_event(4,0,0,0,UIntPtr.Zero); }
        Thread.Sleep(300);
    }
}
'@
$process = Start-Process -FilePath $Executable -ArgumentList @('--app-dir', "`"$testDir`"") -PassThru
try {
    if (-not $process.WaitForInputIdle(15000)) { throw 'GUI did not become input-idle.' }
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    do {
        $handle = [ReviewSmoke]::Find($process.Id)
        if ($handle -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    if ($handle -eq [IntPtr]::Zero) { throw 'Main window not found.' }
    [ReviewSmoke]::SetWindowPos($handle, [IntPtr]::Zero, 100, 100, 1000, 750, 0) | Out-Null
    [ReviewSmoke]::SetForegroundWindow($handle) | Out-Null
    $activation = New-Object -ComObject WScript.Shell
    $activation.AppActivate([int]$process.Id) | Out-Null
    Start-Sleep -Milliseconds 800
    if ([ReviewSmoke]::GetForegroundWindow() -ne $handle) {
        Write-Output 'SKIP: Interactive foreground focus unavailable. No mouse input was sent.'
        return
    }
    $before = [ReviewSmoke]::Bounds($handle)
    [ReviewSmoke]::Drag($before.Left + 720, $before.Top + 16, 80, 50)
    $moved = [ReviewSmoke]::Bounds($handle)
    # Windows may coalesce early mouse moves while entering its native modal
    # move loop. Verify an actual substantial drag, not pixel-exact input timing.
    if (($moved.Left - $before.Left) -lt 40 -or ($moved.Top - $before.Top) -lt 25) {
        throw "Title dragging failed: before=$($before.Left),$($before.Top); after=$($moved.Left),$($moved.Top)"
    }
    if ([ReviewSmoke]::GetForegroundWindow() -ne $handle) {
        throw 'Foreground focus changed; refusing to send resize input to another application.'
    }
    [ReviewSmoke]::Drag($moved.Right - 2, $moved.Bottom - 2, 100, 60)
    $resized = [ReviewSmoke]::Bounds($handle)
    if (($resized.Right - $resized.Left) -lt ($moved.Right - $moved.Left + 90) -or
        ($resized.Bottom - $resized.Top) -lt ($moved.Bottom - $moved.Top + 50)) {
        throw 'Bottom-right edge resizing failed.'
    }
    Write-Output "PASS: native title dragging and edge resizing. Isolated state: $testDir"
} finally {
    $process.Refresh()
    if (-not $process.HasExited) {
        $process.CloseMainWindow() | Out-Null
        if (-not $process.WaitForExit(30000)) {
            $process.Refresh()
            if (-not $process.HasExited) { throw 'GUI did not exit safely; no process was killed.' }
        }
    }
}
