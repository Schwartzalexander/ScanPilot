[CmdletBinding()]
param(
    [string]$ProjectDirectory = (Split-Path $PSScriptRoot -Parent),
    [string]$SevenZip = ''
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$resources = Join-Path $ProjectDirectory 'resources'
$cache = Join-Path $ProjectDirectory 'target\runtime-downloads'
$python = Join-Path $resources 'python'
$tesseract = Join-Path $resources 'tesseract'
$licenses = Join-Path $resources 'licenses'
foreach ($directory in @($cache, $python, $tesseract, $licenses)) {
    New-Item -ItemType Directory -Path $directory -Force | Out-Null
}
function Get-Download([string]$Url, [string]$Destination, [string]$Sha256 = '') {
    if (-not (Test-Path -LiteralPath $Destination)) {
        $temporary = "$Destination.downloading"
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $temporary
        Move-Item -LiteralPath $temporary -Destination $Destination -Force
    }
    if ($Sha256 -and (Get-FileHash -LiteralPath $Destination -Algorithm SHA256).Hash -ne $Sha256) {
        throw "SHA256 mismatch: $Destination. Remove the corrupt cached file and retry."
    }
}
function Assert-NativeExit([string]$Task) {
    if ($LASTEXITCODE -ne 0) { throw "$Task failed (exit $LASTEXITCODE)." }
}

# Official CPython Windows embedded release. Verify Authenticode on extracted executable.
$pythonZip = Join-Path $cache 'python-3.12.10-embed-amd64.zip'
Get-Download 'https://www.python.org/ftp/python/3.12.10/python-3.12.10-embed-amd64.zip' $pythonZip '4acbed6dd1c744b0376e3b1cf57ce906f9dc9e95e68824584c8099a63025a3c3'
Expand-Archive -LiteralPath $pythonZip -DestinationPath $python -Force
$pythonExe = Join-Path $python 'python.exe'
$signature = Get-AuthenticodeSignature -LiteralPath $pythonExe
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'Python Software Foundation') {
    throw "Embedded Python signature is not a trusted Python Software Foundation signature: $($signature.Status)"
}
@('python312.zip', '.', 'Lib\site-packages', 'import site') |
    Set-Content -LiteralPath (Join-Path $python 'python312._pth') -Encoding Ascii
$site = Join-Path $python 'Lib\site-packages'
New-Item -ItemType Directory -Path $site -Force | Out-Null
Add-Type -AssemblyName System.IO.Compression.FileSystem

# Bootstrap pip from its pinned wheel, not a mutable remote executable script.
$pip = Invoke-RestMethod 'https://pypi.org/pypi/pip/25.0.1/json'
$pipWheel = @($pip.urls | Where-Object { $_.filename -eq 'pip-25.0.1-py3-none-any.whl' })[0]
$pipPath = Join-Path $cache $pipWheel.filename
Get-Download $pipWheel.url $pipPath $pipWheel.digests.sha256
$archive = [IO.Compression.ZipFile]::OpenRead($pipPath)
try {
    foreach ($entry in $archive.Entries) {
        if (-not $entry.Name) { continue }
        $destination = Join-Path $site $entry.FullName
        New-Item -ItemType Directory -Path (Split-Path $destination -Parent) -Force | Out-Null
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $destination, $true)
    }
} finally { $archive.Dispose() }

$pymupdf = Invoke-RestMethod 'https://pypi.org/pypi/PyMuPDF/1.26.7/json'
$wheel = @($pymupdf.urls | Where-Object { $_.filename -eq 'pymupdf-1.26.7-cp310-abi3-win_amd64.whl' })[0]
$wheelPath = Join-Path $cache $wheel.filename
Get-Download $wheel.url $wheelPath '425b1befe40d41b72eb0fe211711c7ae334db5eb60307e9dd09066ed060cceba'
& $pythonExe -m pip install --disable-pip-version-check --no-index --no-deps --upgrade --target $site $wheelPath
Assert-NativeExit 'Installing PyMuPDF'
# The source distribution is retained alongside the binary for AGPL compliance review.
$source = @($pymupdf.urls | Where-Object { $_.packagetype -eq 'sdist' })[0]
Get-Download $source.url (Join-Path $licenses $source.filename) '71add8bdc8eb1aaa207c69a13400693f06ad9b927bea976f5d5ab9df0bb489c3'
# PyMuPDF's sdist does not contain MuPDF itself. Include the matching complete
# upstream source release (including its third-party sources), not a GitHub
# snapshot that omits submodules.
Get-Download 'https://mupdf.com/downloads/archive/mupdf-1.26.12-source.tar.gz' (Join-Path $licenses 'mupdf-1.26.12-source.tar.gz') '6baf910928f404167ba49be6340195dec340795724722b331f5a2143f5aa0d01'
Get-Download 'https://raw.githubusercontent.com/ArtifexSoftware/mupdf/1.26.12/COPYING' (Join-Path $licenses 'MuPDF-COPYING.txt')
Copy-Item -LiteralPath (Join-Path $python 'LICENSE.txt') -Destination (Join-Path $licenses 'Python-LICENSE.txt') -Force
Get-ChildItem -LiteralPath $site -Directory -Filter '*.dist-info' | ForEach-Object {
    $target = Join-Path $licenses $_.Name
    New-Item -ItemType Directory -Path $target -Force | Out-Null
    Get-ChildItem -LiteralPath $_.FullName -Recurse -File |
        Where-Object { $_.Name -match 'LICENSE|COPYING|NOTICE|METADATA' } |
        Copy-Item -Destination $target -Force
}

# Extract a real UB Mannheim NSIS release; NEVER run its system installer.
if (-not $SevenZip) {
    $command = Get-Command 7z.exe -ErrorAction SilentlyContinue
    if ($command) { $SevenZip = $command.Source }
    elseif (Test-Path 'C:\Program Files\7-Zip\7z.exe') { $SevenZip = 'C:\Program Files\7-Zip\7z.exe' }
}
if (-not $SevenZip -or -not (Test-Path -LiteralPath $SevenZip -PathType Leaf)) {
    throw '7-Zip is required to extract the Tesseract installer without installing it. Install official 7-Zip or pass -SevenZip <7z.exe>.'
}
$installer = Join-Path $cache 'tesseract-ocr-w64-setup-5.4.0.20240606.exe'
Get-Download 'https://github.com/UB-Mannheim/tesseract/releases/download/v5.4.0.20240606/tesseract-ocr-w64-setup-5.4.0.20240606.exe' $installer 'c885fff6998e0608ba4bb8ab51436e1c6775c2bafc2559a19b423e18678b60c9'
& $SevenZip x -y "-o$tesseract" $installer | Out-Host
Assert-NativeExit 'Extracting Tesseract'
if (-not (Test-Path (Join-Path $tesseract 'tesseract.exe'))) {
    throw 'Unexpected Tesseract installer layout: tesseract.exe is missing.'
}
$data = Join-Path $tesseract 'tessdata'
New-Item -ItemType Directory -Path $data -Force | Out-Null
# Immutable version tag, Apache-2.0 traineddata, smaller fast models.
$languageHashes = @{
    deu = '19d219bbb6672c869d20a9636c6816a81eb9a71796cb93ebe0cb1530e2cdb22d'
    eng = '7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2'
}
foreach ($language in @('deu', 'eng')) {
    Get-Download "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/$language.traineddata" (Join-Path $data "$language.traineddata") $languageHashes[$language]
}
Get-Download 'https://raw.githubusercontent.com/tesseract-ocr/tesseract/5.4.0/LICENSE' (Join-Path $licenses 'Tesseract-LICENSE.txt')
Get-Download 'https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/LICENSE' (Join-Path $licenses 'Tessdata-LICENSE.txt')
Get-Download 'https://raw.githubusercontent.com/UB-Mannheim/tesseract/main/README.md' (Join-Path $licenses 'Tesseract-build-README.md')
# Preserve all upstream binary-component notices (Leptonica, image codecs, GCC runtime, etc.).
Get-ChildItem -LiteralPath $tesseract -Recurse -File |
    Where-Object { $_.Name -match 'LICENSE|COPYING|NOTICE' } | ForEach-Object {
        $name = $_.FullName.Substring($tesseract.Length + 1).Replace('\', '_')
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $licenses $name) -Force
    }
Get-ChildItem -LiteralPath $tesseract -File | Where-Object { $_.Extension -in @('.dll', '.exe') } |
    ForEach-Object {
        [PSCustomObject]@{
            File = $_.Name
            Version = $_.VersionInfo.FileVersion
            Copyright = $_.VersionInfo.LegalCopyright
            SHA256 = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
        }
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $licenses 'Tesseract-binary-inventory.json') -Encoding UTF8
& $pythonExe -I -c "import pymupdf; assert pymupdf.VersionBind == '1.26.7'; print('PyMuPDF', pymupdf.VersionBind)"
Assert-NativeExit 'PyMuPDF import smoke test'
$versionOutput = & (Join-Path $tesseract 'tesseract.exe') --version
Assert-NativeExit 'Tesseract version smoke test'
$versionOutput | Set-Content -LiteralPath (Join-Path $licenses 'Tesseract-runtime-versions.txt') -Encoding UTF8
$versionOutput | Out-Host
& (Join-Path $tesseract 'tesseract.exe') --tessdata-dir $data --list-langs
Assert-NativeExit 'OCR language smoke test'
Get-ChildItem -LiteralPath $cache -File | Where-Object { $_.Extension -ne '.downloading' } |
    Get-FileHash -Algorithm SHA256 |
    Select-Object @{n='File';e={Split-Path $_.Path -Leaf}}, Hash |
    ConvertTo-Json | Set-Content -LiteralPath (Join-Path $resources 'runtime-sha256.json') -Encoding UTF8
Write-Host "Verified runtime prepared in $resources"
