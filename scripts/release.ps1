[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateNotNullOrEmpty()]
    [string]$ReleaseNote,

    [string]$Tag,
    [switch]$AcknowledgeAgpl,
    [switch]$UploadToExistingRelease,
    [switch]$ReplaceExistingAsset,
    [switch]$SkipTests
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repoRoot = Split-Path $PSScriptRoot -Parent
$manifestPath = Join-Path $repoRoot 'Cargo.toml'
if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
    throw "Cargo.toml was not found: $manifestPath"
}
if (-not $AcknowledgeAgpl) {
    throw 'The portable package includes the AGPL-3.0 PyMuPDF/MuPDF runtime. Read THIRD-PARTY-NOTICES.md and pass -AcknowledgeAgpl only when authorized to distribute a compliant combined application.'
}
if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    throw 'GitHub CLI (gh) is not installed or not available in PATH.'
}

$manifest = Get-Content -LiteralPath $manifestPath -Raw
if ($manifest -notmatch '(?m)^version\s*=\s*"([^"]+)"') {
    throw 'Could not read the package version from Cargo.toml.'
}
$version = $Matches[1]
$expectedTag = "v$version"
if (-not $Tag) { $Tag = $expectedTag }
if ($Tag -ne $expectedTag) {
    throw "Release tag '$Tag' does not match Cargo.toml version '$version' (expected '$expectedTag')."
}

Push-Location $repoRoot
$stage = $null
$temporaryZip = $null
try {
    & gh auth status
    if ($LASTEXITCODE -ne 0) { throw 'Not authenticated with GitHub CLI. Run gh auth login first.' }

    $status = @(& git status --porcelain)
    if ($LASTEXITCODE -ne 0) { throw 'Could not inspect Git working-tree status.' }
    $expectedDirtyScript = @('?? scripts/release.ps1', ' M scripts/release.ps1')
    if ($status.Count -gt 0 -and
        (-not $UploadToExistingRelease -or
            @($status | Where-Object { $_ -notin $expectedDirtyScript }).Count -gt 0)) {
        throw 'Release creation requires a clean working tree. Commit or stash changes first.'
    }

    $tracking = (& git rev-parse --abbrev-ref --symbolic-full-name '@{upstream}' 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $tracking) {
        throw 'The current branch must have a configured upstream before creating a release.'
    }
    $head = (& git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Could not read current Git commit.' }
    $upstreamHead = (& git rev-parse $tracking).Trim()
    if ($LASTEXITCODE -ne 0 -or $head -ne $upstreamHead) {
        throw "Current commit is not fully pushed to $tracking. Push it before releasing."
    }

    $release = $null
    # Windows PowerShell 5 turns stderr from a missing `gh release view` into a
    # terminating error under ErrorActionPreference=Stop. List releases using
    # a successful command instead, then request details only for an existing tag.
    $releases = & gh release list --limit 1000 --json tagName | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Could not list GitHub releases.' }
    $existingRelease = @($releases | Where-Object { $_.tagName -eq $Tag } | Select-Object -First 1)
    if ($existingRelease.Count -gt 0) {
        if (-not $UploadToExistingRelease) {
            throw "GitHub release '$Tag' already exists. Use -UploadToExistingRelease only to add the package asset."
        }
        $release = & gh release view $Tag --json tagName,name,url,assets | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw "Could not read GitHub release '$Tag'." }
    } elseif ($UploadToExistingRelease) {
        throw "GitHub release '$Tag' does not exist; cannot upload to an existing release."
    }

    $cargo = (Get-Command cargo.exe -ErrorAction Stop).Source
    if (-not $SkipTests) {
        & $cargo test --locked
        if ($LASTEXITCODE -ne 0) { throw 'cargo test --locked failed.' }
    }
    & $cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'cargo build --release --locked failed.' }

    $exe = Join-Path $repoRoot 'target\release\scanpilot.exe'
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw "Release executable was not produced: $exe"
    }
    if ($versionInfo = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion) {
        if ($versionInfo -ne $version) {
            throw "Release executable version '$versionInfo' does not match package version '$version'."
        }
    }

    $resources = Join-Path $repoRoot 'resources'
    $requiredRuntime = @(
        'python\python.exe',
        'tesseract\tesseract.exe',
        'tesseract\tessdata\deu.traineddata',
        'tesseract\tessdata\eng.traineddata',
        'pdf_worker.py',
        'runtime-sha256.json'
    )
    $runtimeReady = @($requiredRuntime | Where-Object {
        -not (Test-Path -LiteralPath (Join-Path $resources $_) -PathType Leaf)
    }).Count -eq 0
    if (-not $runtimeReady) {
        & (Join-Path $PSScriptRoot 'prepare-runtime.ps1') -ProjectDirectory $repoRoot
        if ($LASTEXITCODE -ne 0) { throw 'Verified PDF/OCR runtime preparation failed.' }
    }

    & (Join-Path $PSScriptRoot 'collect-licenses.ps1') -ProjectDirectory $repoRoot
    if ($LASTEXITCODE -ne 0) { throw 'Rust dependency license collection failed.' }

    $assetsDirectory = Join-Path $repoRoot 'target\release-assets'
    New-Item -ItemType Directory -Path $assetsDirectory -Force | Out-Null
    $assetName = "ScanPilot-$version-portable-win-x64.zip"
    $zip = Join-Path $assetsDirectory $assetName
    if ((Test-Path -LiteralPath $zip) -and -not $ReplaceExistingAsset) {
        throw "Release asset already exists locally: $zip. Pass -ReplaceExistingAsset to replace it."
    }

    $stage = Join-Path $repoRoot ("target\release-staging-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stage | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $stage 'ScanPilot.exe')
    foreach ($directory in @('assets', 'resources')) {
        Copy-Item -LiteralPath (Join-Path $repoRoot $directory) -Destination (Join-Path $stage $directory) -Recurse
    }
    foreach ($file in @(
        'README.md', 'CHANGELOG.md', 'ARCHITECTURE.md', 'ACCEPTANCE.md',
        'IMPLEMENTATION.md', 'THIRD-PARTY-NOTICES.md', 'LICENSE'
    )) {
        $source = Join-Path $repoRoot $file
        if (Test-Path -LiteralPath $source -PathType Leaf) {
            Copy-Item -LiteralPath $source -Destination (Join-Path $stage $file)
        }
    }
    Copy-Item -LiteralPath (Join-Path $repoRoot 'config.default.toml') -Destination (Join-Path $stage 'config.toml')
    Copy-Item -LiteralPath (Join-Path $repoRoot 'prompts') -Destination (Join-Path $stage 'prompts') -Recurse
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'build-and-copy.ps1') -Destination (Join-Path $stage 'build-and-copy.ps1')

    $sourceRoot = Join-Path $stage 'source'
    New-Item -ItemType Directory -Path $sourceRoot | Out-Null
    foreach ($item in @(
        'src', 'scripts', 'assets', 'tests', 'prompts', 'config.default.toml',
        'Cargo.toml', 'Cargo.lock', 'build.rs', 'README.md', 'CHANGELOG.md',
        'ARCHITECTURE.md', 'ACCEPTANCE.md', 'IMPLEMENTATION.md', 'LICENSE',
        'THIRD-PARTY-NOTICES.md'
    )) {
        $source = Join-Path $repoRoot $item
        if (Test-Path -LiteralPath $source) {
            Copy-Item -LiteralPath $source -Destination (Join-Path $sourceRoot $item) -Recurse
        }
    }
    $sourceResources = Join-Path $sourceRoot 'resources'
    New-Item -ItemType Directory -Path $sourceResources -Force | Out-Null
    Get-ChildItem -LiteralPath $resources -File -Filter '*.py' |
        Copy-Item -Destination $sourceResources -Force

    $vendor = Join-Path $sourceRoot 'vendor'
    $vendorConfiguration = & $cargo vendor --locked $vendor
    if ($LASTEXITCODE -ne 0) { throw 'cargo vendor --locked failed.' }
    $vendorConfiguration = ($vendorConfiguration -join [Environment]::NewLine) -replace 'directory\s*=\s*".*"', 'directory = "vendor"'
    $cargoConfig = Join-Path $sourceRoot '.cargo'
    New-Item -ItemType Directory -Path $cargoConfig -Force | Out-Null
    [IO.File]::WriteAllText(
        (Join-Path $cargoConfig 'config.toml'),
        $vendorConfiguration,
        [Text.UTF8Encoding]::new($false)
    )

    Get-ChildItem -LiteralPath $stage -Recurse -Force | ForEach-Object {
        if ($_.LastWriteTime.Year -lt 1980 -or $_.LastWriteTime.Year -gt 2107) {
            $_.LastWriteTime = [DateTime]::new(1980, 1, 1, 0, 0, 0)
        }
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $temporaryZip = "$zip.$([Guid]::NewGuid().ToString('N')).tmp"
    [IO.Compression.ZipFile]::CreateFromDirectory(
        $stage,
        $temporaryZip,
        [IO.Compression.CompressionLevel]::Optimal,
        $false
    )
    Move-Item -LiteralPath $temporaryZip -Destination $zip -Force
    $temporaryZip = $null

    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entries = @{}
        foreach ($entry in $archive.Entries) {
            $name = $entry.FullName.Replace('\', '/')
            if ($entries.ContainsKey($name)) { throw "Duplicate ZIP path: $name" }
            $entries[$name] = $entry
        }
        foreach ($required in @(
            'ScanPilot.exe', 'config.toml', 'prompts/chat.txt',
            'resources/python/python.exe', 'resources/tesseract/tesseract.exe',
            'resources/pdf_worker.py', 'resources/licenses/rust/inventory.csv',
            'source/Cargo.toml', 'source/Cargo.lock', 'source/.cargo/config.toml',
            'source/src/codex.rs'
        )) {
            if (-not $entries.ContainsKey($required)) { throw "Portable ZIP is missing $required." }
        }
        if (@($entries.Keys | Where-Object {
            $_ -match '^(state\.db|embeddings\.db|logs/|temp/|work/|window\.ron|config\.toml\.bak)'
        }).Count -gt 0) {
            throw 'Portable ZIP contains private application state.'
        }
        if (-not @($entries.Keys | Where-Object { $_ -match '^source/vendor/.+/\.cargo-checksum\.json$' }).Count) {
            throw 'Portable ZIP is missing vendored Cargo checksum metadata.'
        }
        $stream = $entries['ScanPilot.exe'].Open()
        $sha = [Security.Cryptography.SHA256]::Create()
        try {
            $zipHash = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '')
            $exeHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
            if ($zipHash -ne $exeHash) { throw 'Portable ZIP executable differs from the verified release build.' }
        } finally {
            $stream.Dispose()
            $sha.Dispose()
        }
    } finally {
        $archive.Dispose()
    }

    if ($release) {
        $assetExists = @($release.assets | Where-Object { $_.name -eq $assetName }).Count -gt 0
        if ($assetExists -and -not $ReplaceExistingAsset) {
            throw "GitHub release already contains '$assetName'. Pass -ReplaceExistingAsset to replace it."
        }
        $uploadArgs = @('release', 'upload', $Tag, $zip)
        if ($ReplaceExistingAsset) { $uploadArgs += '--clobber' }
        & gh @uploadArgs
        if ($LASTEXITCODE -ne 0) { throw "Could not upload '$assetName' to GitHub release '$Tag'." }
    } else {
        $notesPath = Join-Path $stage 'release-notes.md'
        [IO.File]::WriteAllText($notesPath, $ReleaseNote, [Text.UTF8Encoding]::new($false))
        $remoteTag = & git ls-remote --tags origin "refs/tags/$Tag"
        if ($LASTEXITCODE -ne 0) { throw 'Could not inspect tags on origin.' }
        $createArgs = @('release', 'create', $Tag, $zip, '--title', "ScanPilot $version", '--notes-file', $notesPath)
        if ($remoteTag) { $createArgs += '--verify-tag' }
        & gh @createArgs
        if ($LASTEXITCODE -ne 0) { throw "Could not create GitHub release '$Tag'." }
    }

    Write-Host "Release package verified and uploaded: $zip"
    Write-Host "SHA256: $((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash)"
} finally {
    if ($temporaryZip -and (Test-Path -LiteralPath $temporaryZip)) {
        Remove-Item -LiteralPath $temporaryZip -Force
    }
    if ($stage -and (Test-Path -LiteralPath $stage)) {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
    Pop-Location
}
