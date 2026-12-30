#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Archive,
    [Parameter(Mandatory)] [string] $Library,
    [Parameter(Mandatory)] [string] $GoogleClientId,
    [Parameter(Mandatory)] [string] $MicrosoftClientId,
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $Output,
    [string] $MakeNSIS = 'makensis',
    [string] $SevenZip = $(if ($IsWindows) { '7z' } else { '7zz' })
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'package.ps1')

Assert-DirectVersion $Version
Assert-SpokeRegistration $GoogleClientId $MicrosoftClientId $true
$name = "$(Get-SpokeArchiveName $true).zip"
if ($env:SPOKE_BENCHMARK -eq '1' -or (Split-Path -Leaf $Archive) -cne $name) {
    throw "Use the audited distribution $name with benchmarks disabled."
}
$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)
if (Test-Path -LiteralPath $destination) { throw "Refusing to replace $destination." }
$parent = [IO.Directory]::CreateDirectory((Split-Path $destination))
$work = $parent.CreateSubdirectory(".spoke-$([guid]::NewGuid())")
try {
    # Keep both outputs private until compilation succeeds. Validate and
    # compile from the exact ZIP copy that will be distributed.
    $pair = $work.CreateSubdirectory('output').FullName
    $copy = Join-Path $pair $name
    Copy-Item -LiteralPath $Archive -Destination $copy
    $payload = Join-Path $work.FullName 'payload'
    $size = Expand-DirectArchive $copy $payload
    Assert-DirectPayload $payload $Version
    & (Join-Path $PSScriptRoot '../../check-package.ps1') -Folder $payload -Library $Library -Distribution `
        -GoogleClientId $GoogleClientId -MicrosoftClientId $MicrosoftClientId

    & (Join-Path $PSScriptRoot '../../verify-package.ps1') -Archive $copy -CheckNotices

    $script = Join-Path $work.FullName 'setup.nsi'
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'setup.nsi') -Destination $script
    $flag = if ($IsWindows) { '/' } else { '-' }
    & $MakeNSIS "${flag}NOCONFIG" "${flag}WX" "${flag}V2" "${flag}DVERSION=$Version" "${flag}DSIZE_KB=$size" $script
    if ($LASTEXITCODE -ne 0) { throw "NSIS failed with exit code $LASTEXITCODE." }
    $setup = Join-Path $pair 'Spoke-Setup.exe'
    $stream = [IO.File]::OpenRead($setup)
    try {
        $pe = [Reflection.PortableExecutable.PEReader]::new($stream)
        try {
            if ($pe.PEHeaders.PEHeader.Subsystem -ne 'WindowsGui') { throw 'Invalid setup executable.' }
        } finally { $pe.Dispose() }
    } finally { $stream.Dispose() }
    # Compare both private outputs with the original, audited archive.
    & (Join-Path $PSScriptRoot 'verify.ps1') -Archive $Archive -Output $pair -SevenZip $SevenZip
    [IO.Directory]::Move($pair, $destination)
    Get-ChildItem -LiteralPath $destination -File | Get-FileHash -Algorithm SHA256
} finally {
    $work.Delete($true)
}
