[CmdletBinding()]
param(
    [string]$ProjectDirectory = 'D:\dev\Rust\auto-llm-file-renamer',
    [string]$DestinationDirectory = 'D:\Cloud\OneDrive\Temp\Tools\ScanPilot',
    [string]$ExpectedConfigHash = ''
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$sourceExe = Join-Path $ProjectDirectory 'target\release\scanpilot.exe'
$exe = Join-Path $DestinationDirectory 'ScanPilot.exe'
$sourceHash = (Get-FileHash -LiteralPath $sourceExe -Algorithm SHA256).Hash
if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $sourceHash) {
    throw 'Deployed executable differs from the verified release build.'
}
if ($ExpectedConfigHash -and (Get-FileHash -LiteralPath (Join-Path $DestinationDirectory 'config.toml') -Algorithm SHA256).Hash -ne $ExpectedConfigHash) {
    throw 'Existing portable configuration was changed by deployment.'
}
foreach ($required in @(
    'build-and-copy.ps1','README.md','ACCEPTANCE.md',
    'resources\python\python.exe','resources\tesseract\tesseract.exe',
    'resources\tesseract\tessdata\deu.traineddata','resources\tesseract\tessdata\eng.traineddata',
    'resources\pdf_worker.py','prompts\chat.txt','assets\scanpilot.ico'
)) {
    if (-not (Test-Path -LiteralPath (Join-Path $DestinationDirectory $required) -PathType Leaf)) {
        throw "Portable component missing: $required"
    }
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zipPath = Join-Path (Split-Path $DestinationDirectory -Parent) 'ScanPilot-portable.zip'
$zip = [IO.Compression.ZipFile]::OpenRead($zipPath)
try {
    # Windows PowerShell's .NET Framework ZIP writer uses legacy backslashes;
    # newer .NET writers use standard forward slashes. Verify either spelling.
    $entries = @{}
    foreach ($entry in $zip.Entries) {
        $name = $entry.FullName.Replace('\','/')
        if ($entries.ContainsKey($name)) { throw "Duplicate ZIP path: $name" }
        $entries[$name] = $entry
    }
    foreach ($required in @(
        'ScanPilot.exe','config.toml','prompts/chat.txt','resources/pdf_worker.py',
        'source/Cargo.toml','source/Cargo.lock','source/src/values.rs','source/src/store.rs',
        'source/.cargo/config.toml','source/prompts/chat.txt'
    )) {
        if (-not $entries.ContainsKey($required)) { throw "ZIP component missing: $required" }
    }
    $forbidden = @($entries.Keys | Where-Object {
        $_ -match '^(state\.db|embeddings\.db|logs/|temp/|work/|window\.ron|notification-test\.txt)'
    })
    if ($forbidden.Count -gt 0) { throw 'Portable ZIP contains private application state.' }
    if (-not @($entries.Keys | Where-Object { $_ -match '^source/vendor/.+/\.cargo-checksum\.json$' }).Count) {
        throw 'Vendored Cargo checksum metadata is missing.'
    }
    $stream = $entries['ScanPilot.exe'].Open()
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $zipHash = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','')
        if ($zipHash -ne $sourceHash) { throw 'ZIP executable differs from the release build.' }
    } finally { $stream.Dispose(); $sha.Dispose() }
    $reader = [IO.StreamReader]::new($entries['config.toml'].Open())
    try { $template = $reader.ReadToEnd() } finally { $reader.Dispose() }
    if ($template -notmatch 'analysis_model = ""' -or $template -notmatch 'roots = \[\]' -or
        $template -notmatch 'setup_complete = false') {
        throw 'ZIP configuration is not the clean first-run template.'
    }
    Write-Host "PASS: deployed/ZIP executable hashes match, runtime complete, config preserved, ZIP excludes private state."
    Write-Host "SHA256: $sourceHash"
    Write-Host "ZIP: $zipPath ($((Get-Item -LiteralPath $zipPath).Length) bytes; $($zip.Entries.Count) entries)"
} finally { $zip.Dispose() }
