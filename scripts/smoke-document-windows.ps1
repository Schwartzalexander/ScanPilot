[CmdletBinding()]
param(
    [string]$ProjectDirectory = '',
    [string]$ExecutablePath = ''
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $ProjectDirectory) { $ProjectDirectory = Split-Path $PSScriptRoot -Parent }
if (-not $ExecutablePath) { $ExecutablePath = Join-Path $ProjectDirectory 'target\release\scanpilot.exe' }
$python = Join-Path $ProjectDirectory 'resources\python\python.exe'
foreach ($required in @($ExecutablePath, $python)) {
    if (-not (Test-Path -LiteralPath $required)) { throw "Required executable missing: $required" }
}
$testDir = Join-Path "$env:LOCALAPPDATA\Temp\opencode" ("scanpilot-document-windows-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $testDir | Out-Null
$config = Get-Content -LiteralPath (Join-Path $ProjectDirectory 'config.default.toml') -Raw
$config = $config.Replace('start_minimized = true', 'start_minimized = false').
    Replace('minimize_to_tray = true', 'minimize_to_tray = false').
    Replace('close_to_tray = true', 'close_to_tray = false').
    Replace('enabled = true', 'enabled = false')
# Setup stays incomplete: the watcher is gated off, inbox is empty, archive roots are empty.
[IO.File]::WriteAllText((Join-Path $testDir 'config.toml'), $config, [Text.UTF8Encoding]::new($false))
$fixtureScript = Join-Path $testDir 'fixture.py'
[IO.File]::WriteAllText($fixtureScript, @'
import json, pathlib, sqlite3, sys
root = pathlib.Path(sys.argv[1])
missing = root / "missing-fixture" / "Smoke archived.pdf"
assert not missing.exists()
document = {
    "id": "native-window-smoke", "original_name": "Smoke archived.pdf",
    "path": str(missing), "original_hash": "synthetic-only", "current_hash": "synthetic-only",
    "fallback_date": "2026-01-01", "status": "filed", "error": None,
    "pages": [{"number": 1, "width": 600.0, "height": 800.0, "original_text": "",
        "lines": [{"id": "line-1", "text": "Synthetic archived invoice: amount 42 EUR.",
                   "bbox": [20.0, 20.0, 500.0, 40.0]}]}],
    "corrected_pages": [],
    "metadata": {"document_date": "2026-01-01", "sender": "Synthetic sender",
        "recipient": "Synthetic recipient", "document_type": "invoice",
        "subject": "Native window smoke", "reference": "SYNTHETIC-42",
        "description": "Synthetic saved document without a PDF",
         "summary": "Gespeicherte Zusammenfassung ohne PDF.\nSynthetische Rechnung: 42 EUR.",
         "detailed_summary": "Ausführliche gespeicherte Zusammenfassung ohne PDF. Die synthetische Rechnung enthält einen Betrag von 42 EUR.",
        "alternative_descriptions": [], "classification_terms": []},
    "values": [{"kind": "address", "label": "Empfaengeradresse",
        "value": "Synthetic recipient\nFixture Street 1\n12345 Example", "page": 1}],
    "values_version": 1, "names": [], "destinations": [], "duplicate_paths": [],
    "attempts": 0, "retry_after": 0, "modified_at": 1767225600
}
with sqlite3.connect(root / "state.db") as db:
    if len(sys.argv) > 2 and sys.argv[2] == "verify":
        saved = json.loads(db.execute("SELECT body FROM documents WHERE id=?", (document["id"],)).fetchone()[0])
        messages = db.execute("SELECT role,content FROM chat_messages WHERE document_id=? ORDER BY sequence", (document["id"],)).fetchall()
        assert saved == document, "Opening windows changed the saved document"
        assert messages == [("user", "Was ist der Betrag?"), ("assistant", "Der gespeicherte Betrag ist 42 EUR.")], messages
        assert db.execute("SELECT COUNT(*) FROM operations").fetchone()[0] == 0
        assert not missing.exists(), "Smoke unexpectedly created a PDF"
        print("PASS: saved fixture and chat unchanged, no PDF, no operations")
    else:
        db.execute("CREATE TABLE documents(id TEXT PRIMARY KEY, body TEXT NOT NULL)")
        db.execute("INSERT INTO documents VALUES(?,?)", (document["id"], json.dumps(document)))
        db.execute("""CREATE TABLE chat_messages(
            sequence INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE,
            document_id TEXT NOT NULL REFERENCES documents(id),
            role TEXT NOT NULL CHECK(role IN ('user','assistant')),
            content TEXT NOT NULL, created_at TEXT NOT NULL)""")
        for index, (role, content) in enumerate([
            ("user", "Was ist der Betrag?"),
            ("assistant", "Der gespeicherte Betrag ist 42 EUR.")]):
            db.execute("INSERT INTO chat_messages(id,document_id,role,content,created_at) VALUES(?,?,?,?,?)",
                (f"synthetic-message-{index}", document["id"], role, content, "2026-01-01T00:00:00Z"))
        print("Seeded isolated document/chat fixture:", root)
'@, [Text.UTF8Encoding]::new($false))
& $python -I $fixtureScript $testDir
if ($LASTEXITCODE -ne 0) { throw 'Could not seed the isolated SQLite fixture.' }
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class ScanPilotDocumentSmoke {
    public delegate bool EnumProc(IntPtr h, IntPtr p);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc e, IntPtr p);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder t, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    public struct Rect { public int Left,Top,Right,Bottom; }
    public class WindowInfo {
        public long Handle;
        public string Title;
    }
    public static WindowInfo[] Windows(uint expectedPid) {
        var found = new List<WindowInfo>();
        EnumWindows((h,p) => {
            uint owner; GetWindowThreadProcessId(h, out owner);
            if (owner == expectedPid && IsWindowVisible(h)) {
                var text = new StringBuilder(1024); GetWindowText(h,text,1024);
                found.Add(new WindowInfo { Handle = h.ToInt64(), Title = text.ToString() });
            }
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
}
'@
Add-Type -AssemblyName System.Drawing
$process = Start-Process -FilePath $ExecutablePath -ArgumentList @(
    '--app-dir', "`"$testDir`"", '--open-summary', 'native-window-smoke',
    '--open-chat', 'native-window-smoke'
) -PassThru -RedirectStandardOutput (Join-Path $testDir 'stdout.log') -RedirectStandardError (Join-Path $testDir 'stderr.log')
$null = $process.Handle
try {
    # Debug builds have the console subsystem, so WaitForInputIdle can reject
    # them even though eframe creates native windows. Enumerate with a deadline.
    $summaryTitle = 'Zusammenfassungen ' + [char]0x2013 + ' Smoke archived.pdf'
    $chatTitle = 'Fragen stellen ' + [char]0x2013 + ' Smoke archived.pdf'
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    do {
        $process.Refresh()
        if ($process.HasExited) { throw "GUI exited early (exit $($process.ExitCode))." }
        $windows = @([ScanPilotDocumentSmoke]::Windows($process.Id))
        $root = @($windows | Where-Object Title -eq 'ScanPilot')
        $summary = @($windows | Where-Object Title -eq $summaryTitle)
        $chat = @($windows | Where-Object Title -eq $chatTitle)
        if ($root.Count -eq 1 -and $summary.Count -eq 1 -and $chat.Count -eq 1) { break }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    if ($root.Count -ne 1 -or $summary.Count -ne 1 -or $chat.Count -ne 1) {
        $windows | Format-Table | Out-Host
        throw 'Expected distinct main, summary and chat native windows were not created.'
    }
    $expected = @($root[0], $summary[0], $chat[0])
    if (@($expected.Handle | Select-Object -Unique).Count -ne 3) { throw 'Document views share an HWND.' }
    if (-not $process.Responding) { throw 'Document windows are unresponsive.' }
    $expected | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $testDir 'native-windows.json') -Encoding UTF8
    # Capture visible GPU-rendered child windows (PrintWindow is blank with OpenGL).
    foreach ($entry in @(@{Window=$summary[0]; Name='summary-window.png'}, @{Window=$chat[0]; Name='chat-window.png'})) {
        $handle = [IntPtr]$entry.Window.Handle
        $previousDpi = [ScanPilotDocumentSmoke]::SetThreadDpiAwarenessContext([IntPtr](-4))
        try {
            # Keep only this isolated child above its sibling for the capture.
            [ScanPilotDocumentSmoke]::SetWindowPos($handle, [IntPtr](-1), 80, 80, 0, 0, 0x0041) | Out-Null
            [ScanPilotDocumentSmoke]::SetForegroundWindow($handle) | Out-Null
            Start-Sleep -Milliseconds 600
            $rect = [ScanPilotDocumentSmoke+Rect]::new()
            if (-not [ScanPilotDocumentSmoke]::GetWindowRect($handle, [ref]$rect)) { throw 'Could not read child window bounds.' }
            $bitmap = [Drawing.Bitmap]::new($rect.Right - $rect.Left, $rect.Bottom - $rect.Top)
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bitmap.Size)
                $bitmap.Save((Join-Path $testDir $entry.Name), [Drawing.Imaging.ImageFormat]::Png)
            } finally { $graphics.Dispose(); $bitmap.Dispose() }
        } finally {
            [ScanPilotDocumentSmoke]::SetWindowPos($handle, [IntPtr](-2), 0, 0, 0, 0, 0x0013) | Out-Null
            if ($previousDpi -ne [IntPtr]::Zero) {
                [ScanPilotDocumentSmoke]::SetThreadDpiAwarenessContext($previousDpi) | Out-Null
            }
        }
    }
    # Close children first and verify the parent remains alive.
    foreach ($window in @($summary[0], $chat[0])) {
        [ScanPilotDocumentSmoke]::PostMessage([IntPtr]$window.Handle, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(10)
    do {
        $childrenOpen = [ScanPilotDocumentSmoke]::IsWindow([IntPtr]$summary[0].Handle) -or
            [ScanPilotDocumentSmoke]::IsWindow([IntPtr]$chat[0].Handle)
        if (-not $childrenOpen) { break }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    if ($childrenOpen) { throw 'Document windows did not close gracefully.' }
    $process.Refresh()
    if ($process.HasExited) { throw 'Closing document windows unexpectedly exited the app.' }
    [ScanPilotDocumentSmoke]::PostMessage([IntPtr]$root[0].Handle, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    if (-not $process.WaitForExit(15000)) { throw 'Main window did not shut down gracefully.' }
    if ($process.ExitCode -ne 0) { throw "Native window smoke exited with $($process.ExitCode)." }
    if (-not (Test-Path -LiteralPath (Join-Path $testDir 'window.ron'))) { throw 'Portable window state was not saved.' }
    & $python -I $fixtureScript $testDir verify
    if ($LASTEXITCODE -ne 0) { throw 'Saved fixture changed during native window smoke.' }
    [ordered]@{
        passed = $true; process_id = $process.Id; executable = $ExecutablePath
        windows = $expected; graceful_child_close = $true; graceful_root_close = $true
        missing_pdf = $true; saved_document_and_chat_unchanged = $true
    } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $testDir 'result.json') -Encoding UTF8
    Write-Host 'PASS: three distinct native HWNDs, saved summary/chat without PDF, graceful child and root close.'
    Write-Host "Artifacts: $testDir"
} finally {
    $process.Refresh()
    if (-not $process.HasExited) {
        # Only send close requests to this smoke's own process; never terminate other instances.
        foreach ($window in [ScanPilotDocumentSmoke]::Windows($process.Id)) {
            [ScanPilotDocumentSmoke]::PostMessage([IntPtr]$window.Handle, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
        }
    }
}
