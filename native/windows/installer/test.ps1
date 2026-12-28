#Requires -Version 7.4
# No SDK, application build, certificates or network access required.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'package.ps1')

function Assert-Rejected([scriptblock] $Action, [string] $Message) {
    try { & $Action }
    catch {
        if ($_.Exception.Message -notlike "$Message*") { throw }
        return
    }
    throw "Expected rejection: $Message"
}

$identity = @{
    IdentityName = 'Example.Spoke'
    Publisher = 'CN=Example & Tools, O=Example, C=US'
    PublisherDisplayName = 'Example & Tools'
    Version = '65535.12.0.0'
}
$manifest = [xml](New-SpokeManifest @identity).OuterXml
$app = $manifest.Package.Applications.Application
if ($manifest.Package.Identity.Name -cne $identity.IdentityName -or
    $manifest.Package.Identity.Publisher -cne $identity.Publisher -or
    $manifest.Package.Properties.PublisherDisplayName -cne $identity.PublisherDisplayName -or
    $manifest.Package.Identity.Version -cne $identity.Version -or
    $manifest.Package.Identity.ProcessorArchitecture -cne 'x64' -or
    $app.Executable -cne 'SpokeMail.exe' -or $app.RuntimeBehavior -cne 'packagedClassicApp' -or
    $app.TrustLevel -cne 'mediumIL' -or
    $manifest.Package.Capabilities.ChildNodes.Count -ne 2 -or
    $manifest.Package.Capabilities.FirstChild.Name -cne 'runFullTrust' -or
    $manifest.Package.Capabilities.LastChild.Name -cne 'systemAIModels' -or
    $manifest.Package.Capabilities.LastChild.NamespaceURI -cne 'http://schemas.microsoft.com/appx/manifest/systemai/windows10') {
    throw 'Incorrect desktop application manifest.'
}
foreach ($name in 'ab', 'CON', 'Invalid.', 'Bad_Name', 'A/Name', ('a' * 51)) {
    Assert-Rejected { New-SpokeManifest $name 'CN=Example' Example '1.0.0.0' } 'Invalid MSIX'
}
foreach ($version in '0.1.0.0', '1.2.3', '1.0.0.1', '01.0.0.0', '1.65536.1.0', '1.0.0.0/other') {
    Assert-Rejected { New-SpokeManifest Example 'CN=Example' Example $version } 'Use major'
}
Assert-Rejected { New-SpokeManifest Example Example Example '1.0.0.0' } 'Use the public'
Assert-Rejected { New-SpokeManifest Example 'CN=, O=Example' Example '1.0.0.0' } 'Use the public'
Assert-Rejected {
    New-SpokeManifest Example 'CN=Example, OID.2.25.311729368913984317654407730594956997722=1' Example '1.0.0.0'
} 'Use the public'
Assert-Rejected { New-SpokeManifest Example 'CN=Example' ' ' '1.0.0.0' } 'Enter the publisher'

$temp = [IO.Directory]::CreateTempSubdirectory('spoke-msix-test-').FullName
try {
    $stage = Join-Path $temp 'stage'
    $archive = Join-Path $temp 'test.zip'
    foreach ($path in '../escape.dll', '/root.dll', 'spoke.dll:stream.dll', 'SPOKE.DLL', 'Debug/app.dll',
                      'SpokeBenchmark.dll', 'SpokeSample.dll', 'Spoke.Probe.dll', 'test.pdb', 'secret.pfx', 'trace.log', 'other.exe',
                      'AppxManifest.xml', 'SpokeAssets/Tile.png', 'fr/Spoke.resources.dll') {
        $zip = [IO.Compression.ZipFile]::Open($archive, 'Create')
        try {
            [void] $zip.CreateEntry('spoke.dll')
            [void] $zip.CreateEntry($path)
        } finally { $zip.Dispose() }
        if ($path -eq 'fr/Spoke.resources.dll') {
            Expand-SpokeArchive $archive $stage
        } else {
            Assert-Rejected { Expand-SpokeArchive $archive $stage } '*ZIP*'
            if (Test-Path -LiteralPath $stage) { throw 'Archive was extracted before path validation.' }
        }
        Remove-Item -LiteralPath $archive
    }
    $manifest.Save((Join-Path $stage 'AppxManifest.xml'))
    $expected = Get-SpokeHashes $stage
    Assert-SpokePayload $expected $stage
    $extra = Join-Path $stage 'extra.dll'
    Set-Content -LiteralPath $extra 'extra'
    Assert-Rejected { Assert-SpokePayload $expected $stage } 'Unexpected extra'
    Remove-Item -LiteralPath $extra
    $binary = Join-Path $stage 'spoke.dll'
    Set-Content -LiteralPath $binary 'changed'
    Assert-Rejected { Assert-SpokePayload $expected $stage } 'Missing or changed'
    Remove-Item -LiteralPath $binary
    Assert-Rejected { Assert-SpokePayload $expected $stage } 'Missing or changed'
} finally { Remove-Item -LiteralPath $temp -Recurse -Force }
Write-Output 'MSIX identity, ZIP, and extracted payload tests passed.'
