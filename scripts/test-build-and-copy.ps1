# Synthetic deployment regression tests. All process discovery/termination/launch
# and Cargo invocations are mocked: no real application is stopped or started.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$sourceScript = Join-Path $PSScriptRoot 'build-and-copy.ps1'
$testRoot = Join-Path "$env:LOCALAPPDATA\Temp\opencode" ("scanpilot-build-test-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $testRoot | Out-Null

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}
function New-TestProcess([int]$ProcessId) {
    $instance = [PSCustomObject]@{ Id = $ProcessId; HasExited = $false; ExitCode = 0 }
    $instance | Add-Member ScriptMethod Refresh {}
    $instance | Add-Member ScriptMethod WaitForExit { param([int]$Milliseconds) return $this.HasExited }
    return $instance
}
function Get-Command {
    [CmdletBinding()]
    param([string]$Name)
    if ($Name -ne 'cargo.exe') { throw "Unexpected command discovery: $Name" }
    return [PSCustomObject]@{ Source = 'mock-cargo.exe' }
}
function Get-Process {
    [CmdletBinding()]
    param([string]$Name)
    Assert-True ($Name -eq 'ScanPilot') 'Must target ScanPilot only.'
    return @($global:ScanPilotBuildTestState.Instances | Where-Object { -not $_.HasExited })
}
function Start-Process {
    [CmdletBinding()]
    param(
        [string]$FilePath, [string[]]$ArgumentList, [string]$WorkingDirectory,
        [switch]$NoNewWindow, [switch]$Wait, [switch]$PassThru,
        [string]$RedirectStandardOutput, [string]$RedirectStandardError
    )
    if ($FilePath -like '*\taskkill.exe') {
        Assert-True ($Wait -and $PassThru) 'Termination must be awaited.'
        Assert-True (($ArgumentList -contains '/T') -and ($ArgumentList -contains '/F')) 'Must force-stop child processes too.'
        Assert-True ($ArgumentList[0] -eq '/PID') 'Must stop exact PIDs, not unrelated process names.'
        $id = [int]$ArgumentList[1]
        $global:ScanPilotBuildTestState.Events.Add("kill:$id")
        if (-not $global:ScanPilotBuildTestState.KillFails) {
            $global:ScanPilotBuildTestState.Instances | Where-Object { $_.Id -eq $id } | ForEach-Object { $_.HasExited = $true }
        }
        return [PSCustomObject]@{ ExitCode = $(if ($global:ScanPilotBuildTestState.KillFails) { 5 } else { 0 }) }
    }
    if ($FilePath -eq 'mock-cargo.exe') {
        $operation = $ArgumentList[0]
        $global:ScanPilotBuildTestState.Events.Add("cargo:$operation")
        $output = if ($operation -eq 'metadata') { '{"packages":[]}' } else { '' }
        [IO.File]::WriteAllText($RedirectStandardOutput, $output)
        [IO.File]::WriteAllText($RedirectStandardError, 'Synthetic Cargo log')
        if ($operation -eq 'build' -and $global:ScanPilotBuildTestState.ReopenDuringBuild) {
            $global:ScanPilotBuildTestState.Instances.Add((New-TestProcess 202))
        }
        return [PSCustomObject]@{ ExitCode = $(if ($operation -eq 'build' -and $global:ScanPilotBuildTestState.BuildFails) { 1 } else { 0 }) }
    }
    if ($FilePath -eq (Join-Path $global:ScanPilotBuildTestState.Destination 'ScanPilot.exe')) {
        Assert-True ($WorkingDirectory -eq $global:ScanPilotBuildTestState.Destination) 'Must launch the deployed application in its own directory.'
        Assert-True ($ArgumentList -contains '--open') 'Startup must open the window, not hide it in the tray.'
        Assert-True (-not $Wait) 'Do not wait for the lifetime of the GUI.'
        Assert-True (Test-Path -LiteralPath $FilePath -PathType Leaf) 'Do not launch before deployment finishes.'
        $global:ScanPilotBuildTestState.Events.Add('launch')
        $application = New-TestProcess 303
        if ($global:ScanPilotBuildTestState.StartFails) {
            $application.HasExited = $true
            $application.ExitCode = 9
        }
        return $application
    }
    throw "Unexpected real process invocation blocked: $FilePath"
}

foreach ($scenario in @('running', 'not-running', 'build-fails', 'deployment-fails', 'kill-fails', 'start-fails')) {
    $root = Join-Path $testRoot $scenario
    $project = Join-Path $root 'project'
    $destination = Join-Path $root 'portable'
    New-Item -ItemType Directory -Path $project -Force | Out-Null
    foreach ($directory in @('scripts', 'prompts', 'assets', 'target\release', 'resources\python', 'resources\tesseract\tessdata')) {
        New-Item -ItemType Directory -Path (Join-Path $project $directory) -Force | Out-Null
    }
    foreach ($file in @('Cargo.toml', 'config.default.toml', 'target\release\scanpilot.exe',
        'resources\python\python.exe', 'resources\tesseract\tesseract.exe',
        'resources\tesseract\tessdata\deu.traineddata', 'resources\tesseract\tessdata\eng.traineddata')) {
        [IO.File]::WriteAllText((Join-Path $project $file), 'Synthetic test fixture; never executed.')
    }
    [IO.File]::WriteAllText((Join-Path $project 'scripts\collect-licenses.ps1'), '# Mock license collection for synthetic fixtures.')
    [IO.File]::WriteAllText((Join-Path $project 'prompts\metadata.txt'), 'Factory prompt')
    Copy-Item -LiteralPath $sourceScript -Destination (Join-Path $project 'scripts\build-and-copy.ps1')
    if ($scenario -eq 'deployment-fails') {
        [IO.File]::WriteAllText($destination, 'Not a directory; deployment must fail.')
    } else {
        New-Item -ItemType Directory -Path (Join-Path $destination 'prompts') -Force | Out-Null
        foreach ($file in @('config.toml', 'state.db', 'prompts\metadata.txt')) {
            [IO.File]::WriteAllText((Join-Path $destination $file), "Preserve $file")
        }
    }
    $global:ScanPilotBuildTestState = @{
        Destination = $destination
        Instances = [Collections.Generic.List[object]]::new()
        Events = [Collections.Generic.List[string]]::new()
        KillFails = $scenario -eq 'kill-fails'
        BuildFails = $scenario -eq 'build-fails'
        StartFails = $scenario -eq 'start-fails'
        ReopenDuringBuild = $scenario -eq 'running'
    }
    if ($scenario -ne 'not-running') { $global:ScanPilotBuildTestState.Instances.Add((New-TestProcess 101)) }
    if ($scenario -eq 'running') { $global:ScanPilotBuildTestState.Instances.Add((New-TestProcess 102)) }
    $failure = $null
    try { & $sourceScript -ProjectDirectory $project -DestinationDirectory $destination -SkipRuntime }
    catch { $failure = $_ }
    $success = $scenario -in @('running', 'not-running')
    Assert-True (($null -eq $failure) -eq $success) "Unexpected result for ${scenario}: $failure"
    $events = $global:ScanPilotBuildTestState.Events
    if ($scenario -in @('build-fails', 'deployment-fails', 'kill-fails')) {
        Assert-True (-not $events.Contains('launch')) "$scenario must never restart an old/partially updated application."
    } else {
        Assert-True ($events.Contains('launch')) "$scenario did not launch the deployed application."
    }
    if ($scenario -eq 'running') {
        Assert-True ($events.IndexOf('kill:101') -lt $events.IndexOf('cargo:test')) 'Stop before tests/build.'
        Assert-True ($events.IndexOf('kill:102') -lt $events.IndexOf('cargo:build')) 'Stop every initial instance.'
        Assert-True ($events.IndexOf('kill:202') -gt $events.IndexOf('cargo:build')) 'Stop instances reopened during build.'
        Assert-True ($events.IndexOf('launch') -gt $events.IndexOf('cargo:metadata')) 'Launch only after all deployment work succeeds.'
    }
    if ($scenario -eq 'kill-fails') {
        Assert-True (-not $events.Contains('cargo:build')) 'Failed termination must abort before building.'
    }
    if ($success) {
        foreach ($file in @('config.toml', 'state.db', 'prompts\metadata.txt')) {
            Assert-True ([IO.File]::ReadAllText((Join-Path $destination $file)) -eq "Preserve $file") "Modified user state: $file"
        }
        Assert-True ([IO.File]::ReadAllText((Join-Path $destination 'build-and-copy.ps1')) -eq [IO.File]::ReadAllText($sourceScript)) 'Deployment must retain the updated script.'
    }
    Write-Output "PASS: $scenario"
}
Write-Output "All six synthetic build/restart scenarios passed. Fixtures: $testRoot"
