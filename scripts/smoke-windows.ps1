[CmdletBinding()]
param([string]$ProjectDirectory = '')
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $ProjectDirectory) { $ProjectDirectory = Split-Path $PSScriptRoot -Parent }
$exe = Join-Path $ProjectDirectory 'target\release\scanpilot.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "Release executable missing: $exe" }
$testDir = Join-Path "$env:LOCALAPPDATA\Temp\opencode" ("scanpilot-ui-smoke-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $testDir -Force | Out-Null
$config = Get-Content -LiteralPath (Join-Path $ProjectDirectory 'config.default.toml') -Raw
$config = $config.Replace('start_minimized = true','start_minimized = false').
    Replace('close_to_tray = true','close_to_tray = false')
[IO.File]::WriteAllText((Join-Path $testDir 'config.toml'), $config, [Text.UTF8Encoding]::new($false))
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class ScanPilotSmoke {
    public delegate bool EnumProc(IntPtr h, IntPtr p);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc e, IntPtr p);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder t, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int z, uint f);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    public struct Rect { public int Left,Top,Right,Bottom; }
    public static IntPtr FindAppWindow(uint expectedPid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h,p) => {
            uint owner; GetWindowThreadProcessId(h, out owner);
            if (owner == expectedPid && IsWindowVisible(h)) {
                var text = new StringBuilder(512); GetWindowText(h,text,512);
                if (text.ToString() == "ScanPilot") { found = h; return false; }
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
'@
Add-Type -AssemblyName System.Drawing
$process = Start-Process -FilePath $exe -ArgumentList @('--app-dir',"`"$testDir`"") -PassThru
try {
    if (-not $process.WaitForInputIdle(15000)) { throw 'GUI did not become input-idle.' }
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    do {
        $process.Refresh()
        if ($process.HasExited) { throw "GUI exited before its window was created (exit $($process.ExitCode))." }
        $handle = [ScanPilotSmoke]::FindAppWindow($process.Id)
        if ($handle -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    if ($handle -eq [IntPtr]::Zero) { throw 'ScanPilot main window was not created.' }
    if (-not $process.Responding) { throw 'ScanPilot main window is unresponsive.' }
    [ScanPilotSmoke]::SetWindowPos($handle,[IntPtr]::Zero,80,80,1280,850,0x0040) | Out-Null
    [ScanPilotSmoke]::SetForegroundWindow($handle) | Out-Null
    Start-Sleep -Milliseconds 700
    $second = Start-Process -FilePath $exe -ArgumentList @('--app-dir',"`"$testDir`"") -PassThru
    if (-not $second.WaitForExit(10000) -or $second.ExitCode -ne 0) { throw 'Second instance did not route focus and exit successfully.' }
    [ScanPilotSmoke]::ShowWindow($handle,3) | Out-Null
    Start-Sleep -Milliseconds 300
    $process.Refresh()
    if (-not $process.Responding) { throw 'Maximized GUI is unresponsive.' }
    [ScanPilotSmoke]::ShowWindow($handle,9) | Out-Null
    [ScanPilotSmoke]::PostMessage($handle,0x0010,[IntPtr]::Zero,[IntPtr]::Zero) | Out-Null
    if (-not $process.WaitForExit(15000)) { throw 'GUI did not shut down gracefully.' }
    if ($process.ExitCode -ne 0) { throw "GUI smoke failed with exit $($process.ExitCode)." }
    if (-not (Test-Path (Join-Path $testDir 'window.ron'))) { throw 'Portable window state was not saved.' }
    # Capture egui's actual GPU-rendered content rather than unrelated desktop
    # pixels or the blank surface returned by Win32 PrintWindow for OpenGL.
    $imagePath = Join-Path $testDir 'rendered-ui.png'
    $capture = Start-Process -FilePath $exe -ArgumentList @('--app-dir',"`"$testDir`"",'--screenshot-output',"`"$imagePath`"") -PassThru
    $null = $capture.Handle
    if (-not $capture.WaitForExit(30000)) { throw 'Rendered-UI diagnostic did not finish.' }
    if (-not (Test-Path -LiteralPath $imagePath)) { throw 'Rendered-UI diagnostic did not produce its PNG.' }
    $pixels = [Drawing.Bitmap]::new($imagePath)
    try {
        $colors = [Collections.Generic.HashSet[int]]::new()
        for ($y=0; $y -lt $pixels.Height; $y+=17) {
            for ($x=0; $x -lt $pixels.Width; $x+=17) {
                $colors.Add($pixels.GetPixel($x,$y).ToArgb()) | Out-Null
            }
        }
        if ($colors.Count -lt 10) { throw 'Rendered UI is unexpectedly blank.' }
    } finally { $pixels.Dispose() }
    Write-Host "PASS: native window, rendered controls, responsive resize/maximize, single instance, graceful close, portable state."
    Write-Host "Artifacts: $testDir"
} finally {
    if (-not $process.HasExited) {
        # Only the process created by this isolated test is eligible for cleanup.
        $process.CloseMainWindow() | Out-Null
    }
}
