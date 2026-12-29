#Requires -Version 7.4
# Build a distribution candidate with fictional registrations. Never sign or upload it.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Library,
    [string] $HostLibrary,
    [scriptblock] $CheckArchive
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$build = Join-Path $PSScriptRoot '../build.ps1'
$pack = Join-Path $PSScriptRoot 'pack.ps1'
. (Join-Path $PSScriptRoot '../package-checks.ps1')

function Assert-Rejected([scriptblock] $Check, [string] $Reason) {
    try { & $Check }
    catch {
        if (-not $_.Exception.Message.Contains($Reason)) { throw }
        return
    }
    throw "Expected to reject $Reason"
}

$directory = Join-Path $PSScriptRoot '../Desktop/bin/package'
$archive = Join-Path $directory 'Spoke-win-x64.zip'
$msix = Join-Path $directory 'Spoke-win-x64-1.0.0.0-unsigned.msix'
foreach ($candidate in $archive, $msix) {
    if (Test-Path -LiteralPath $candidate) { throw "Move the existing release output before this test: $candidate" }
}
if ((Get-SpokeArchiveName $true) -eq (Get-SpokeArchiveName $false)) { throw 'Development path overlaps a distribution.' }
$registration = @{
    Library = $Library
    Distribution = $true
    GoogleClientId = '000000000000-spoke-test.apps.googleusercontent.com'
    MicrosoftClientId = '11111111-1111-4111-8111-111111111111'
}
$identity = @{
    IdentityName = 'Example.Spoke'
    Publisher = 'CN=Example'
    PublisherDisplayName = 'Example'
    Version = '1.0.0.0'
}

Assert-Rejected { & $pack @identity -Library $Library -Distribution -DryRun } 'Both public OAuth client IDs'
Assert-Rejected { Assert-SpokeRegistration 'bad' $registration.MicrosoftClientId $true } 'Invalid Google'
Assert-Rejected { Assert-SpokeRegistration $registration.GoogleClientId 'bad' $true } 'Invalid Microsoft'
try {
    & $build @registration -HostLibrary $HostLibrary
    if (-not (Test-Path -LiteralPath $archive)) { throw 'Missing test ZIP.' }
    $wrong = $registration.Clone()
    $wrong.GoogleClientId = '000000000000-wrong.apps.googleusercontent.com'
    Assert-Rejected { & $pack @identity @wrong -DryRun } 'Unexpected Google client ID'
    $wrong = $registration.Clone()
    $wrong.MicrosoftClientId = '22222222-2222-4222-8222-222222222222'
    Assert-Rejected { & $pack @identity @wrong -DryRun } 'Unexpected Microsoft client ID'
    & $pack @identity @registration -DryRun:(!$IsWindows)
    if ($IsWindows -and -not (Test-Path -LiteralPath $msix)) { throw 'Missing test MSIX.' }
    if ($CheckArchive) { & $CheckArchive $archive }

    # A rejected replacement must not leave the preceding ZIP at the release path.
    Assert-Rejected { & $build -Library $Library -Distribution } 'Both public OAuth client IDs'
    if (Test-Path -LiteralPath $archive) { throw 'Rejected release left a stale ZIP.' }
    Write-Output 'Windows package registration tests passed.'
} finally {
    foreach ($candidate in $archive, $msix) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { Remove-Item -LiteralPath $candidate -Force }
    }
}
