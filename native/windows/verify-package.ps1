#Requires -Version 7.4
[CmdletBinding()]
param(
    [string] $Archive = (Join-Path $PSScriptRoot 'Desktop/bin/package/Spoke-win-x64-development.zip'),
    [switch] $CheckNotices,
    [string] $Python = $(if ($IsWindows) { 'python' } else { 'python3' })
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$archivePath = (Resolve-Path -LiteralPath $Archive).Path
$project = Join-Path $PSScriptRoot 'Desktop/Spoke.Desktop.csproj'
$check = Join-Path $PSScriptRoot '../../scripts/windows_package_files.py'

# Windows SDK installations can supply apphost directly. Restore the same RID into
# a fresh graph so the verifier has a NuGet archive and an exact version for every
# pack, even those already installed on this computer. Pruning still needs SDK data.
$packs = dotnet msbuild $project -nologo -getProperty:NetCoreTargetingPackRoot
if ($LASTEXITCODE -ne 0 -or !$packs -or !(Test-Path -LiteralPath $packs -PathType Container)) {
    throw 'Cannot locate .NET targeting packs for dependency pruning.'
}
$work = [IO.Directory]::CreateTempSubdirectory('spoke-package-')
try {
    $empty = $work.CreateSubdirectory('packs').FullName
    $build = Join-Path $work.FullName 'artifacts'
    $assets = Join-Path $build 'obj/Spoke.Desktop/project.assets.json'
    $properties = @("-p:NetCoreTargetingPackRoot=$empty", "-p:PrunePackageTargetingPackRoots=$packs")
    dotnet restore $project -r win-x64 --artifacts-path $build @properties
    if ($LASTEXITCODE -ne 0) { throw 'Cannot restore the Windows dependency graph.' }
    & $Python -B $check $archivePath --assets $assets
    if ($LASTEXITCODE -ne 0) { throw 'Windows package verification failed.' }
    if ($CheckNotices) {
        $notices = Join-Path $PSScriptRoot '../../scripts/notices.py'
        & $Python -B $notices check --app windows --windows-assets $assets --built "windows=$archivePath"
        if ($LASTEXITCODE -ne 0) { throw 'Windows dependency notices are out of date.' }
    }
} finally {
    $work.Delete($true)
}
