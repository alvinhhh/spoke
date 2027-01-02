#Requires -Version 7.4
[CmdletBinding()]
param(
    # The Windows engine that goes into the package.
    [string] $Library,
    # The same engine for this computer, used by the tests. On Windows that is the one above. Other systems cannot load it.
    [string] $HostLibrary,
    [string] $GoogleClientId,
    [string] $MicrosoftClientId,
    [switch] $Distribution,
    [switch] $CompileOnly,
    # Publish a checked app folder for run.ps1 without running smoke tests or making a ZIP.
    [switch] $LocalApp,
    # Publish SpokeSample.exe for test-desktop.ps1. It opens fictional mail and nothing else, and no package may hold it.
    [switch] $SampleApp
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
# Both leave a folder to start from. Neither runs the smoke tests or makes a ZIP.
$folderOnly = $LocalApp -or $SampleApp
if ($folderOnly -and ($CompileOnly -or $Distribution -or ($LocalApp -and $SampleApp))) {
    throw 'LocalApp and SampleApp cannot be combined with each other, CompileOnly or Distribution.'
}
if ($SampleApp -and ($GoogleClientId -or $MicrosoftClientId)) { throw 'The sample test program signs in nowhere. Leave out the client IDs.' }
$desktop = Join-Path $PSScriptRoot 'Desktop/Spoke.Desktop.csproj'
$smoke = Join-Path $PSScriptRoot 'Smoke/Spoke.Smoke.csproj'

function Invoke-DotNet {
    & dotnet @args
    if ($LASTEXITCODE -ne 0) { throw "dotnet failed with exit code $LASTEXITCODE" }
}

. (Join-Path $PSScriptRoot 'package-checks.ps1')
. (Join-Path $PSScriptRoot 'installer/package.ps1')
$output = Join-Path $PSScriptRoot 'Desktop/bin/package'
$name = Get-SpokeArchiveName $Distribution.IsPresent
$archive = Join-Path $output "$name.zip"
# Never leave an older ZIP at the requested output path when this build fails.
if (-not $CompileOnly -and -not $folderOnly -and (Test-Path -LiteralPath $archive -PathType Leaf)) {
    Remove-Item -LiteralPath $archive -Force
}
if ($Distribution) {
    if ($CompileOnly -or $env:SPOKE_BENCHMARK -eq '1') { throw 'Distribution requires a full build without benchmarks.' }
}
Assert-SpokeRegistration $GoogleClientId $MicrosoftClientId $Distribution.IsPresent

if ($CompileOnly) {
    Invoke-DotNet run --project $smoke -c Release '--' --contract-only
    Invoke-DotNet build $desktop -c Release '-p:WindowsAppSDKSelfContained=false' '-t:Compile'
    return
}

$built = Join-Path $PSScriptRoot '../../target'
if (-not $Library) {
    $target = ($IsWindows -or $Distribution) ? 'x86_64-pc-windows-msvc' : 'x86_64-pc-windows-gnu'
    $Library = Join-Path $built "$target/release/spoke.dll"
}
if (-not $HostLibrary) { $HostLibrary = $IsWindows ? $Library : (Join-Path $built ($IsMacOS ? 'debug/libspoke.dylib' : 'debug/libspoke.so')) }
$Library = (Resolve-Path -LiteralPath $Library).Path
$connector = Join-Path (Split-Path -Parent $Library) 'spoke-handoff.exe'
if (-not (Test-Path -LiteralPath $connector -PathType Leaf)) { throw 'Build spoke-handoff for Windows beside spoke.dll.' }
$HostLibrary = (Resolve-Path -LiteralPath $HostLibrary).Path

# An engine built before the client refuses the calls that were added since. "tracking" also occurs in engines without that call.
$text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Library))
Assert-SpokeEngine $text

$properties = @("-p:SpokeLibrary=$Library")
if ($GoogleClientId) {
    $properties += "-p:GoogleClientId=$GoogleClientId"
}
if ($MicrosoftClientId) { $properties += "-p:MicrosoftClientId=$([guid]::Parse($MicrosoftClientId))" }
if ($Distribution) { $properties += '-p:SpokeDistribution=true' }
if ($SampleApp) { $properties += '-p:SpokeSample=true' }

if (-not $folderOnly) {
    Invoke-DotNet run --project $smoke -c Release '--' $HostLibrary
}

[void][IO.Directory]::CreateDirectory($output)
$workspace = Join-Path $output ([guid]::NewGuid().ToString('N'))
$folder = Join-Path $workspace 'app'
$copy = Join-Path $workspace 'unpacked'
$staged = Join-Path $workspace "$name.partial"
try {
    # CompileOnly embeds a shared-runtime manifest. Reusing that assembly can
    # leave a self-contained executable without WinUI class registrations.
    $artifacts = Join-Path $workspace 'artifacts'
    Invoke-DotNet publish $desktop -c Release -r win-x64 --self-contained true --artifacts-path $artifacts -o $folder @properties
    Copy-Item -LiteralPath $connector -Destination (Join-Path $folder 'spoke-handoff.exe')
    if (-not $folderOnly) {
        [IO.Compression.ZipFile]::CreateFromDirectory($folder, $staged)
        Expand-SpokeArchive $staged $copy
        $folder = $copy
    }
    # The package checks are for the program people install. They refuse the test program by its name.
    if (-not $SampleApp) {
        & (Join-Path $PSScriptRoot 'check-package.ps1') -Folder $folder -Library $Library -Distribution:$Distribution `
            -GoogleClientId $GoogleClientId -MicrosoftClientId $MicrosoftClientId
    }
    if ($folderOnly) {
        # Replace the whole folder so stale dependencies cannot survive a rebuild.
        $app = Join-Path $output ($SampleApp ? 'sample' : 'local')
        $previous = Join-Path $workspace 'previous'
        if (Test-Path -LiteralPath $app -PathType Container) {
            [IO.Directory]::Move($app, $previous)
        }
        try { [IO.Directory]::Move($folder, $app) }
        catch {
            if ([IO.Directory]::Exists($previous)) { [IO.Directory]::Move($previous, $app) }
            throw
        }
        Write-Output (Join-Path $app ($SampleApp ? 'SpokeSample.exe' : 'SpokeMail.exe'))
        return
    }
    if ($Distribution) {
        & (Join-Path $PSScriptRoot 'verify-package.ps1') -Archive $staged
    }
    [IO.File]::Move($staged, $archive)
} finally {
    if (Test-Path -LiteralPath $workspace) { Remove-Item -LiteralPath $workspace -Recurse -Force }
}
if (-not $IsWindows) { Write-Output 'The app was put together on another system and has not been started.' }
Write-Output $archive
