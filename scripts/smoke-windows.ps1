[CmdletBinding()]
param([string]$ProjectDirectory = '')
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $ProjectDirectory) { $ProjectDirectory = Split-Path $PSScriptRoot -Parent }
$exe = Join-Path $ProjectDirectory 'target\release\scanpilot.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "Release executable missing: $exe" }
if (Get-Process -Name ScanPilot -ErrorAction SilentlyContinue) { throw 'Exit the existing ScanPilot before running isolated GUI tests.' }
$testDir = Join-Path "$env:LOCALAPPDATA\Temp\opencode" ("scanpilot-ui-smoke-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $testDir -Force | Out-Null
$config = Get-Content -LiteralPath (Join-Path $ProjectDirectory 'config.default.toml') -Raw
$config = $config.Replace('setup_complete = false','setup_complete = true')
[IO.File]::WriteAllText((Join-Path $testDir 'config.toml'), $config, [Text.UTF8Encoding]::new($false))
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class ScanPilotSmoke {
    public delegate bool EnumProc(IntPtr h, IntPtr p);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc e, IntPtr p);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder t, int n);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder t, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int z, uint f);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    public struct Rect { public int Left,Top,Right,Bottom; }
    public static IntPtr FindTrayWindow(uint expectedPid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h,p) => {
            uint owner; GetWindowThreadProcessId(h, out owner);
            if (owner == expectedPid) {
                var name = new StringBuilder(512); GetClassName(h,name,512);
                if (name.ToString() == "tray_icon_app") { found=h; return false; }
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static IntPtr FindAppWindow(uint expectedPid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h,p) => {
            uint owner; GetWindowThreadProcessId(h, out owner);
            if (owner == expectedPid) {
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
$trayHandle = [IntPtr]::Zero
$routes = @{}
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
    Start-Sleep -Milliseconds 1200
    if ([ScanPilotSmoke]::IsWindowVisible($handle)) { throw 'Configured tray startup did not hide the main window.' }
    function Assert-Restored([string]$Label) {
        $deadline = [DateTime]::UtcNow.AddSeconds(10)
        do {
            if ([ScanPilotSmoke]::IsWindowVisible($handle) -and -not [ScanPilotSmoke]::IsIconic($handle)) { break }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)
        Start-Sleep -Milliseconds 800
        if (-not [ScanPilotSmoke]::IsWindowVisible($handle) -or [ScanPilotSmoke]::IsIconic($handle)) { throw "$Label did not durably restore the window." }
    }
    function Activate-App([string[]]$ActivationArgs) {
        $activation = Start-Process -FilePath $exe -ArgumentList (@('--app-dir',"`"$testDir`"") + $ActivationArgs) -PassThru
        if (-not $activation.WaitForExit(10000) -or $activation.ExitCode -ne 0) { throw 'Activation process failed.' }
    }
    Activate-App @('--open')
    Assert-Restored 'Startup activation'
    $trayHandle = [ScanPilotSmoke]::FindTrayWindow($process.Id)
    if ($trayHandle -eq [IntPtr]::Zero) { throw 'Isolated tray callback window not found.' }
    $routes = @{}
    $routeDeadline = [DateTime]::UtcNow.AddSeconds(5)
    do {
        Get-ChildItem -LiteralPath (Join-Path $testDir 'logs') -File | ForEach-Object {
            foreach ($line in (Get-Content -LiteralPath $_.FullName)) {
                if ($line -match 'Tray route (Open|Settings|History|Exit): (\d+)') { $routes[$Matches[1]] = [int]$Matches[2] }
            }
        }
        if ($routes.Count -eq 4) { break }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $routeDeadline)
    if ($routes.Count -ne 4) { throw 'Native tray menu routes were not registered.' }
    for ($cycle = 0; $cycle -lt 3; $cycle++) {
        [ScanPilotSmoke]::ShowWindow($handle,0) | Out-Null
        Start-Sleep -Milliseconds 600
        if ([ScanPilotSmoke]::IsWindowVisible($handle)) { throw 'Native hide failed.' }
        Activate-App @('--open')
        Assert-Restored "Hidden activation $cycle"
        [ScanPilotSmoke]::ShowWindow($handle,6) | Out-Null
        Start-Sleep -Milliseconds 800
        Activate-App @('--document','synthetic-missing-document')
        Assert-Restored "Notification document activation $cycle"
        [ScanPilotSmoke]::ShowWindow($handle,0) | Out-Null
        Start-Sleep -Milliseconds 600
        # Exercise the actual native menu callback, with its registered menu ID.
        # Target only the tray window belonging to this isolated process.
        $route = @('Open','Settings','History')[$cycle]
        [ScanPilotSmoke]::PostMessage($trayHandle,0x0111,[IntPtr]$routes[$route],[IntPtr]::Zero) | Out-Null
        Assert-Restored "Native tray menu $route"
    }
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
    Start-Sleep -Milliseconds 1000
    if ([ScanPilotSmoke]::IsWindowVisible($handle)) { throw 'Close-to-tray did not hide the window.' }
    [ScanPilotSmoke]::PostMessage($trayHandle,0x0111,[IntPtr]$routes['Open'],[IntPtr]::Zero) | Out-Null
    Assert-Restored 'Close-to-tray menu restoration'
    [ScanPilotSmoke]::ShowWindow($handle,0) | Out-Null
    [ScanPilotSmoke]::PostMessage($trayHandle,0x0111,[IntPtr]$routes['Exit'],[IntPtr]::Zero) | Out-Null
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
    Write-Host "PASS: tray startup, native Open/Settings/History/Exit menu callbacks, close-to-tray, repeated hidden/minimized OPEN and notification DOC restoration, native rendering, portable state."
    Write-Host "Artifacts: $testDir"
} finally {
    if (-not $process.HasExited) {
        # Only the process created by this isolated test is eligible for cleanup.
        if ($trayHandle -and $routes -and $routes.ContainsKey('Exit')) {
            [ScanPilotSmoke]::PostMessage($trayHandle,0x0111,[IntPtr]$routes['Exit'],[IntPtr]::Zero) | Out-Null
        } else {
            $process.CloseMainWindow() | Out-Null
        }
    }
}
