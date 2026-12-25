[CmdletBinding()]
param([string]$ProjectDirectory = '')
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $ProjectDirectory) { $ProjectDirectory = Split-Path $PSScriptRoot -Parent }
$destination = Join-Path $ProjectDirectory 'resources\licenses\rust'
New-Item -ItemType Directory -Path $destination -Force | Out-Null
Push-Location $ProjectDirectory
try {
    $logRoot = Join-Path $ProjectDirectory 'target'
    New-Item -ItemType Directory -Path $logRoot -Force | Out-Null
    $stdout = Join-Path $logRoot 'license-metadata.json'
    $stderr = Join-Path $logRoot 'license-metadata.stderr.log'
    $process = Start-Process -FilePath (Get-Command cargo.exe).Source `
        -ArgumentList @('metadata','--format-version','1','--locked') `
        -WorkingDirectory $ProjectDirectory -NoNewWindow -Wait -PassThru `
        -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    if ($process.ExitCode -ne 0) {
        throw "cargo metadata failed: $(Get-Content -LiteralPath $stderr -Raw)"
    }
    $metadata = Get-Content -LiteralPath $stdout -Raw | ConvertFrom-Json
    $inventory = foreach ($package in $metadata.packages) {
        if ($package.name -eq 'scanpilot') { continue }
        $root = Split-Path $package.manifest_path -Parent
        $output = Join-Path $destination "$($package.name)-$($package.version)"
        New-Item -ItemType Directory -Path $output -Force | Out-Null
        $files = @(Get-ChildItem -LiteralPath $root -File -Recurse |
            Where-Object { $_.Name -match '^(LICENSE|LICENCE|COPYING|COPYRIGHT|NOTICE)([-._].*)?$' })
        foreach ($file in $files) {
            $relative = $file.FullName.Substring($root.Length + 1)
            $target = Join-Path $output $relative
            New-Item -ItemType Directory -Path (Split-Path $target -Parent) -Force | Out-Null
            Copy-Item -LiteralPath $file.FullName -Destination $target -Force
        }
        [PSCustomObject]@{
            Name = $package.name; Version = $package.version; License = $package.license
            Repository = $package.repository; NoticeFiles = $files.Count
        }
    }
    $inventory | Sort-Object Name,Version |
        Export-Csv -LiteralPath (Join-Path $destination 'inventory.csv') -NoTypeInformation -Encoding UTF8
    $missing = @($inventory | Where-Object { $_.NoticeFiles -eq 0 })
    if ($missing.Count -gt 0) {
        Write-Warning "Packages without separate upstream notice files: $(($missing.Name) -join ', '). SPDX licenses retained in inventory.csv."
    }
    Write-Host "Collected Rust dependency licenses for $($inventory.Count) packages."
} finally {
    Pop-Location
}
