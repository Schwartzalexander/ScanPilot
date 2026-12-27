[CmdletBinding()]
param(
    [string]$ProjectDirectory = 'D:\dev\Rust\auto-llm-file-renamer',
    [string]$DestinationDirectory = 'D:\Cloud\OneDrive\Temp\Tools\ScanPilot',
    [switch]$SkipRuntime,
    [switch]$SkipTests,
    [switch]$CreateZip,
    [switch]$AcknowledgeAgpl
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not (Test-Path -LiteralPath (Join-Path $ProjectDirectory 'Cargo.toml'))) {
    throw "ScanPilot project not found: $ProjectDirectory"
}
if ($CreateZip -and -not $AcknowledgeAgpl) {
    throw 'The PDF runtime is AGPL-3.0, not MIT-only. Read THIRD-PARTY-NOTICES.md and pass -AcknowledgeAgpl only when authorized to distribute a compliant combined application.'
}
$cargo = (Get-Command cargo.exe -ErrorAction Stop).Source
function Stop-ScanPilotInstances {
    # Explicitly requested update behavior: kill only ScanPilot process trees,
    # including their PDF/OCR workers, and wait before replacing application files.
    $running = @(Get-Process -Name ScanPilot -ErrorAction SilentlyContinue | Sort-Object Id -Unique)
    foreach ($instance in $running) {
        $instance.Refresh()
        if ($instance.HasExited) { continue }
        Write-Warning "Force-stopping ScanPilot PID $($instance.Id) and its child processes. Active document processing may be interrupted."
        $killer = Start-Process -FilePath (Join-Path $env:WINDIR 'System32\taskkill.exe') `
            -ArgumentList @('/PID', $instance.Id.ToString(), '/T', '/F') `
            -NoNewWindow -Wait -PassThru
        if (-not $instance.WaitForExit(15000)) {
            throw "Could not stop ScanPilot PID $($instance.Id) (taskkill exit $($killer.ExitCode)). Deployment cancelled."
        }
    }
}
Stop-ScanPilotInstances
function Invoke-Cargo {
    param([string[]]$Arguments, [switch]$Capture)
    $logDirectory = Join-Path $ProjectDirectory 'target\build-logs'
    New-Item -ItemType Directory -Path $logDirectory -Force | Out-Null
    $id = [Guid]::NewGuid().ToString('N')
    $stdout = Join-Path $logDirectory "$id.stdout.log"
    $stderr = Join-Path $logDirectory "$id.stderr.log"
    $quoted = @($Arguments | ForEach-Object {
        if ($_ -match '\s') { '"' + $_ + '"' } else { $_ }
    })
    $process = Start-Process -FilePath $cargo -ArgumentList $quoted `
        -WorkingDirectory $ProjectDirectory -NoNewWindow -Wait -PassThru `
        -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    if ($process.ExitCode -ne 0) {
        throw "cargo $($Arguments -join ' ') failed (exit $($process.ExitCode)).`n$(Get-Content -LiteralPath $stderr -Raw)"
    }
    if ($Capture) { return Get-Content -LiteralPath $stdout -Raw }
    Get-Content -LiteralPath $stdout | ForEach-Object { Write-Host $_ }
    Get-Content -LiteralPath $stderr | ForEach-Object { Write-Host $_ }
}
Push-Location $ProjectDirectory
try {
    if (-not $SkipRuntime) {
        & (Join-Path $ProjectDirectory 'scripts\prepare-runtime.ps1') -ProjectDirectory $ProjectDirectory
    }
    if (-not $SkipTests) {
        Invoke-Cargo -Arguments @('test','--locked')
    }
    Invoke-Cargo -Arguments @('build','--release','--locked')
    & (Join-Path $ProjectDirectory 'scripts\collect-licenses.ps1') -ProjectDirectory $ProjectDirectory
    $exe = Join-Path $ProjectDirectory 'target\release\scanpilot.exe'
    if (-not (Test-Path -LiteralPath $exe)) { throw "Missing built executable: $exe" }
    foreach ($required in @('python\python.exe', 'tesseract\tesseract.exe', 'tesseract\tessdata\deu.traineddata', 'tesseract\tessdata\eng.traineddata')) {
        if (-not (Test-Path -LiteralPath (Join-Path $ProjectDirectory "resources\$required"))) { throw "Runtime missing: $required" }
    }
    # Also stop instances opened while the build was running.
    Stop-ScanPilotInstances
    New-Item -ItemType Directory -Path $DestinationDirectory -Force | Out-Null
    # Copy only application-owned files. No wildcard/mirror at the portable root.
    # config.toml, state.db (including WAL), prompts, logs and temp are untouched.
    $temporaryExe = Join-Path $DestinationDirectory 'ScanPilot.exe.update'
    Copy-Item -LiteralPath $exe -Destination $temporaryExe -Force
    Move-Item -LiteralPath $temporaryExe -Destination (Join-Path $DestinationDirectory 'ScanPilot.exe') -Force
    foreach ($directory in @('resources', 'assets')) {
        $source = Join-Path $ProjectDirectory $directory
        $target = Join-Path $DestinationDirectory $directory
        New-Item -ItemType Directory -Path $target -Force | Out-Null
        Get-ChildItem -LiteralPath $source -Force | Copy-Item -Destination $target -Recurse -Force
    }
    $promptDirectory = Join-Path $DestinationDirectory 'prompts'
    New-Item -ItemType Directory -Path $promptDirectory -Force | Out-Null
    foreach ($prompt in Get-ChildItem -LiteralPath (Join-Path $ProjectDirectory 'prompts') -File) {
        $target = Join-Path $promptDirectory $prompt.Name
        if (-not (Test-Path -LiteralPath $target)) { Copy-Item -LiteralPath $prompt.FullName -Destination $target }
    }
    if (-not (Test-Path -LiteralPath (Join-Path $DestinationDirectory 'config.toml'))) {
        Copy-Item -LiteralPath (Join-Path $ProjectDirectory 'config.default.toml') -Destination (Join-Path $DestinationDirectory 'config.toml')
    }
    foreach ($file in @('README.md', 'CHANGELOG.md', 'ARCHITECTURE.md', 'ACCEPTANCE.md', 'IMPLEMENTATION.md', 'THIRD-PARTY-NOTICES.md', 'LICENSE', 'config.default.toml')) {
        $source = Join-Path $ProjectDirectory $file
        if (Test-Path -LiteralPath $source) { Copy-Item -LiteralPath $source -Destination $DestinationDirectory -Force }
    }
    Copy-Item -LiteralPath (Join-Path $ProjectDirectory 'scripts\build-and-copy.ps1') -Destination (Join-Path $DestinationDirectory 'build-and-copy.ps1') -Force
    # Inventory and ship actual resolved dependency license files, not a hand-maintained guess.
    $metadata = Invoke-Cargo -Arguments @('metadata','--locked','--format-version','1') -Capture
    $packages = ($metadata | ConvertFrom-Json).packages
    $licenseRoot = Join-Path $DestinationDirectory 'resources\licenses\rust'
    New-Item -ItemType Directory -Path $licenseRoot -Force | Out-Null
    $packages | Select-Object name, version, license, repository |
        ConvertTo-Json | Set-Content -LiteralPath (Join-Path $licenseRoot 'dependencies.json') -Encoding UTF8
    foreach ($package in $packages) {
        $directory = Split-Path $package.manifest_path -Parent
        $target = Join-Path $licenseRoot "$($package.name)-$($package.version)"
        New-Item -ItemType Directory -Path $target -Force | Out-Null
        Get-ChildItem -LiteralPath $directory -File |
            Where-Object { $_.Name -match '^(LICENSE|COPYING|NOTICE)' } |
            Copy-Item -Destination $target -Force
    }
    if ($CreateZip) {
        # Fresh staging excludes all personal config, OCR, database and log data.
        $stage = Join-Path $ProjectDirectory ("target\package-" + [Guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $stage -Force | Out-Null
        foreach ($item in @('ScanPilot.exe', 'resources', 'assets', 'README.md', 'CHANGELOG.md', 'ARCHITECTURE.md', 'ACCEPTANCE.md', 'IMPLEMENTATION.md', 'THIRD-PARTY-NOTICES.md', 'LICENSE', 'build-and-copy.ps1')) {
            $source = Join-Path $DestinationDirectory $item
            if (Test-Path -LiteralPath $source) { Copy-Item -LiteralPath $source -Destination $stage -Recurse -Force }
        }
        Copy-Item -LiteralPath (Join-Path $ProjectDirectory 'config.default.toml') -Destination (Join-Path $stage 'config.toml')
        Copy-Item -LiteralPath (Join-Path $ProjectDirectory 'prompts') -Destination (Join-Path $stage 'prompts') -Recurse
        $sourceRoot = Join-Path $stage 'source'
        New-Item -ItemType Directory -Path $sourceRoot -Force | Out-Null
        foreach ($item in @('src', 'scripts', 'assets', 'tests', 'prompts', 'config.default.toml', 'Cargo.toml', 'Cargo.lock', 'build.rs', 'README.md', 'CHANGELOG.md', 'ARCHITECTURE.md', 'ACCEPTANCE.md', 'IMPLEMENTATION.md', 'LICENSE', 'THIRD-PARTY-NOTICES.md')) {
            $source = Join-Path $ProjectDirectory $item
            if (Test-Path -LiteralPath $source) { Copy-Item -LiteralPath $source -Destination $sourceRoot -Recurse -Force }
        }
        # Include the worker's editable source without bundling the runtime twice.
        $sourceResources = Join-Path $sourceRoot 'resources'
        New-Item -ItemType Directory -Path $sourceResources -Force | Out-Null
        Get-ChildItem -LiteralPath (Join-Path $ProjectDirectory 'resources') -File -Filter '*.py' |
            Copy-Item -Destination $sourceResources -Force
        $vendorConfig = Invoke-Cargo -Arguments @('vendor','--locked',(Join-Path $sourceRoot 'vendor')) -Capture
        $cargoConfig = Join-Path $sourceRoot '.cargo'
        New-Item -ItemType Directory -Path $cargoConfig -Force | Out-Null
        # Cargo's generated directory path may be absolute; make the shipped source portable.
        $vendorConfig = $vendorConfig -replace 'directory = ".*"', 'directory = "vendor"'
        [IO.File]::WriteAllText((Join-Path $cargoConfig 'config.toml'),$vendorConfig,[Text.UTF8Encoding]::new($false))
        $zip = Join-Path (Split-Path $DestinationDirectory -Parent) 'ScanPilot-portable.zip'
        # Vendored crate files can carry Unix-epoch timestamps, outside ZIP's
        # 1980..2107 range. Normalize only our private staging copies.
        Get-ChildItem -LiteralPath $stage -Recurse -Force | ForEach-Object {
            if ($_.LastWriteTime.Year -lt 1980 -or $_.LastWriteTime.Year -gt 2107) {
                $_.LastWriteTime = [DateTime]::new(1980,1,1,0,0,0)
            }
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $temporaryZip = "$zip.$([Guid]::NewGuid().ToString('N')).tmp"
        try {
            # Unlike Compress-Archive, include hidden Cargo metadata as well.
            [IO.Compression.ZipFile]::CreateFromDirectory($stage,$temporaryZip,[IO.Compression.CompressionLevel]::Optimal,$false)
            Move-Item -LiteralPath $temporaryZip -Destination $zip -Force
        } finally {
            if (Test-Path -LiteralPath $temporaryZip) { Remove-Item -LiteralPath $temporaryZip -Force }
        }
        Write-Host "Portable ZIP (no personal state): $zip"
    }
    Write-Host "Build verified and deployed to $DestinationDirectory. Existing configuration and state preserved."
} finally { Pop-Location }
# This is deliberately outside finally: failed builds/deployments must not
# launch a stale or partially updated application. --open overrides tray startup.
$application = Start-Process -FilePath (Join-Path $DestinationDirectory 'ScanPilot.exe') `
    -ArgumentList @('--open') -WorkingDirectory $DestinationDirectory -PassThru
if ($application.WaitForExit(1500) -and $application.ExitCode -ne 0) {
    throw "ScanPilot failed to start (exit $($application.ExitCode))."
}
Write-Host "ScanPilot started from $DestinationDirectory (PID $($application.Id))."
