#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $IdentityName,
    [Parameter(Mandatory)] [string] $Publisher,
    [Parameter(Mandatory)] [string] $PublisherDisplayName,
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $Library,
    [string] $GoogleClientId,
    [string] $MicrosoftClientId,
    [switch] $Distribution,
    [switch] $DryRun
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'package.ps1')
. (Join-Path $PSScriptRoot '../package-checks.ps1')
Assert-SpokeRegistration $GoogleClientId $MicrosoftClientId $Distribution.IsPresent

function Find-WindowsSdk {
    $root = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
    $versions = Get-ChildItem -LiteralPath $root -Directory |
        Where-Object { $_.Name -match '^10\.0\.\d+\.\d+$' -and [version]$_.Name -ge [version]'10.0.22621.0' } |
        Sort-Object { [version]$_.Name } -Descending
    foreach ($versionDir in $versions) {
        $bin = Join-Path $versionDir.FullName 'x64'
        if ((Test-Path -LiteralPath "$bin/makeappx.exe") -and (Test-Path -LiteralPath "$bin/makepri.exe")) { return $bin }
    }
    throw 'Install the Windows SDK 10.0.22621 or newer with MakeAppx and MakePri.'
}

function Invoke-SdkTool([string] $Tool) {
    & (Join-Path $sdk $Tool) @args
    if ($LASTEXITCODE -ne 0) { throw "$Tool failed with exit code $LASTEXITCODE." }
}

function New-SpokeAssets([string] $Source, [string] $Folder) {
    [void] [IO.Directory]::CreateDirectory($Folder)
    Add-Type -AssemblyName System.Drawing.Common
    $icon = [Drawing.Icon]::new($Source, 256, 256)
    try {
        $sourceImage = $icon.ToBitmap()
        try {
            $logos = @{ 'Icon' = 44; 'Tile' = 150; 'StoreLogo' = 50; 'Icon.scale-200' = 88; 'Icon.scale-400' = 176 }
            foreach ($logo in $logos.GetEnumerator()) {
                $bitmap = [Drawing.Bitmap]::new($sourceImage, $logo.Value, $logo.Value)
                try { $bitmap.Save((Join-Path $Folder "$($logo.Key).png"), [Drawing.Imaging.ImageFormat]::Png) }
                finally { $bitmap.Dispose() }
            }
        } finally { $sourceImage.Dispose() }
    } finally { $icon.Dispose() }
}

$manifest = New-SpokeManifest $IdentityName $Publisher $PublisherDisplayName $Version
$output = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../Desktop/bin/package'))
$name = Get-SpokeArchiveName $Distribution.IsPresent
$archive = Join-Path $output "$name.zip"
$target = Join-Path $output "$name-$Version-unsigned.msix"
$check = Join-Path $PSScriptRoot '../check-package.ps1'
if ($env:SPOKE_BENCHMARK -eq '1') { throw 'Disable benchmarks before packaging.' }
if (-not $DryRun) {
    if (-not $IsWindows) { throw 'Use Windows for MSIX packaging, or use -DryRun to check the input ZIP and identity.' }
    if (Test-Path -LiteralPath $target) { throw "Refusing to replace $target." }
    $sdk = Find-WindowsSdk
}

$temp = [IO.Directory]::CreateTempSubdirectory('spoke-msix-').FullName
try {
    $stage = Join-Path $temp 'stage'
    Expand-SpokeArchive $archive $stage
    $validation = @{ Library = $Library }
    if ($Distribution) { $validation.Distribution = $true }
    if ($GoogleClientId) { $validation.GoogleClientId = $GoogleClientId }
    if ($MicrosoftClientId) { $validation.MicrosoftClientId = $MicrosoftClientId }
    & $check -Folder $stage @validation
    $manifest.Save((Join-Path $stage 'AppxManifest.xml'))
    if ($DryRun) {
        Write-Output "Checked ZIP and manifest inputs for $IdentityName $Version. No MSIX created."
        return
    }

    # Merge WinUI's resource map under this package's identity. Only index
    # the runtime PRI and logos. Keep all scale and language variants together.
    $index = Join-Path $temp 'index'
    $assets = Join-Path $index 'SpokeAssets'
    New-SpokeAssets (Join-Path $stage 'Spoke.ico') $assets
    Move-Item -LiteralPath (Join-Path $stage 'resources.pri') -Destination (Join-Path $index 'runtime.pri')
    $config = Join-Path $temp 'priconfig.xml'
    Invoke-SdkTool 'makepri.exe' createconfig /cf $config /dq lang-en-US /pv 10.0.0
    $xml = [xml] (Get-Content -LiteralPath $config -Raw)
    foreach ($split in $xml.SelectNodes('/resources/packaging')) { [void] $split.ParentNode.RemoveChild($split) }
    $xml.Save($config)
    Invoke-SdkTool 'makepri.exe' new /cf $config /pr $index /in $IdentityName /of (Join-Path $stage 'resources.pri')
    Move-Item -LiteralPath $assets -Destination $stage

    $expected = Get-SpokeHashes $stage
    $msix = Join-Path $temp 'Spoke.msix'
    $unpacked = Join-Path $temp 'unpacked'
    Invoke-SdkTool 'makeappx.exe' pack /d $stage /p $msix /h SHA256
    Invoke-SdkTool 'makeappx.exe' unpack /p $msix /d $unpacked
    Assert-SpokePayload $expected $unpacked
    & $check -Folder $unpacked @validation
    $dump = Join-Path $temp 'resources.xml'
    Invoke-SdkTool 'makepri.exe' dump /if (Join-Path $unpacked 'resources.pri') /of $dump
    $map = [xml] (Get-Content -LiteralPath $dump -Raw)
    if ($map.PriInfo.ResourceMap.name -cne $IdentityName) { throw 'Wrong MSIX resource map identity.' }

    [IO.File]::Move($msix, $target)
    Write-Output $target
} finally {
    Remove-Item -LiteralPath $temp -Force -Recurse
}
