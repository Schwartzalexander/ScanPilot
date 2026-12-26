[CmdletBinding()]
param(
    [string]$ProjectDirectory = '',
    [Parameter(Mandatory=$true)][string]$Model,
    [string]$BaseUrl = 'http://127.0.0.1:11434',
    [switch]$Dense
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $ProjectDirectory) { $ProjectDirectory = Split-Path $PSScriptRoot -Parent }
$fixtureRoot = Join-Path "$env:LOCALAPPDATA\Temp\opencode" ("scanpilot-ollama-smoke-" + [Guid]::NewGuid().ToString('N'))
$testDir = Join-Path $fixtureRoot 'app'
New-Item -ItemType Directory -Path $testDir -Force | Out-Null
$archive = Join-Path $fixtureRoot 'archive'
foreach ($directory in @('Vehicles\Tesla Model 3\Insurance','Insurance\Allianz','Unrelated\Recipes')) {
    New-Item -ItemType Directory -Path (Join-Path $archive $directory) -Force | Out-Null
}
$config = Get-Content -LiteralPath (Join-Path $ProjectDirectory 'config.default.toml') -Raw
$config = $config.Replace('analysis_model = ""',('analysis_model = ' + ($Model | ConvertTo-Json -Compress))).
    Replace('base_url = "http://localhost:11434"',('base_url = ' + ($BaseUrl | ConvertTo-Json -Compress))).
    Replace('roots = []',("roots = ['" + $archive + "']"))
[IO.File]::WriteAllText((Join-Path $testDir 'config.toml'),$config,[Text.UTF8Encoding]::new($false))
New-Item -ItemType Junction -Path (Join-Path $testDir 'resources') -Target (Join-Path $ProjectDirectory 'resources') | Out-Null
$python = Join-Path $ProjectDirectory 'resources\python\python.exe'
$sample = Join-Path $fixtureRoot 'input\scanner-1999-01-01.pdf'
if ($Dense) {
    & $python -I (Join-Path $ProjectDirectory 'scripts\create-smoke-fixture.py') $sample --dense
} else {
    & $python -I (Join-Path $ProjectDirectory 'scripts\create-smoke-fixture.py') $sample
}
if ($LASTEXITCODE -ne 0) { throw 'Synthetic fixture generation failed.' }
$before = (Get-FileHash -LiteralPath $sample -Algorithm SHA256).Hash
$start = [Diagnostics.ProcessStartInfo]::new()
$start.FileName = Join-Path $ProjectDirectory 'target\release\scanpilot.exe'
$start.Arguments = "--app-dir `"$testDir`" --test-pdf `"$sample`""
$start.UseShellExecute = $false
$start.RedirectStandardError = $true
$start.RedirectStandardOutput = $true
$process = [Diagnostics.Process]::new()
$process.StartInfo = $start
if (-not $process.Start()) { throw 'Could not start diagnostic process.' }
$errorOutput = $process.StandardError.ReadToEndAsync()
$standardOutput = $process.StandardOutput.ReadToEndAsync()
if (-not $process.WaitForExit(600000)) {
    # This process is an isolated non-mutating diagnostic, not a live inbox worker.
    Stop-Process -Id $process.Id -Force
    throw "Synthetic Ollama test timed out. Artifacts: $testDir"
}
$process.WaitForExit()
[IO.File]::WriteAllText((Join-Path $testDir 'stderr.log'),$errorOutput.Result)
[IO.File]::WriteAllText((Join-Path $testDir 'stdout.log'),$standardOutput.Result)
if ($process.ExitCode -ne 0) { throw "Synthetic Ollama test failed (exit $($process.ExitCode)): $($errorOutput.Result); see $testDir\logs" }
$report = Get-Content -LiteralPath (Join-Path $testDir 'test-result.json') -Raw | ConvertFrom-Json
if ($before -ne (Get-FileHash -LiteralPath $sample -Algorithm SHA256).Hash -or -not $report.input_unchanged) {
    throw 'Test mode modified the input.'
}
if (@($report.pages).Count -ne 1 -or @($report.names).Count -lt 1) { throw 'Test report is incomplete.' }
if ($Dense -and @($report.pages[0].lines).Count -le 24) { throw 'Dense fixture did not exercise multiple line batches.' }
if (@($report.pages[0].lines).Count -ne @($report.corrected_pages[0].lines).Count) { throw 'Correction lost document lines.' }
if ($report.metadata.document_date -ne '2026-12-25') { throw "Incorrect document date: $($report.metadata.document_date)" }
if (@($report.destinations).Count -lt 1) { throw 'No archive suggestions produced for the synthetic invoice.' }
if (-not (@($report.destinations | Where-Object { $_.path -like '*Vehicles*Tesla*' }).Count) -or
    -not (@($report.destinations | Where-Object { $_.path -like '*Insurance*Allianz' }).Count)) {
    throw 'Synthetic classification must retain both vehicle and insurer-specific hierarchies.'
}
Write-Host "PASS: actual scanned OCR, numeric-capable correction, local Ollama metadata/naming/ranking; input unchanged."
Write-Host "Preferred name: $($report.names[0])"
if ($report.PSObject.Properties.Name -contains 'correction_state') {
    Write-Host "Correction: $($report.correction_state); complete lines: $(@($report.corrected_pages[0].lines).Count)"
}
Write-Host "Destinations: $(($report.destinations.path) -join ', ')"
Write-Host "Artifacts: $testDir"
