#Requires -Version 7.4
[CmdletBinding()]
param(
    [string] $Archive,
    [switch] $Install,
    [switch] $Launch,
    [string] $MakeNSIS = 'makensis',
    [string] $SevenZip = $(if ($IsWindows) { '7z' } else { '7zz' })
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'package.ps1')
if ($Install -and !$Archive) { throw 'The installation test needs a distribution ZIP.' }
if ($Launch -and !$Install) { throw 'The launch test needs an installation.' }

function Assert-Rejected([scriptblock] $Action, [string] $Expected) {
    try { & $Action }
    catch {
        if ($_.Exception.Message -notlike "*$Expected*") { throw }
        return
    }
    throw "Expected rejection mentioning $Expected."
}

foreach ($version in '1.0.0', '1.65535.65535') { Assert-DirectVersion $version }
foreach ($version in '0.1.1', '2.0.0', '1.01.0', '1.65536.1', '1.0.0.0', '1.0.0-preview', '1.2.3/other') {
    Assert-Rejected { Assert-DirectVersion $version } 'stable'
}
$source = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'setup.nsi') -Raw
if ($source -match '(?i)RMDir\s+/r|Delete\s+"[^"]*[*?]|HKLM|SpokeMail\\|RequestExecutionLevel\s+(admin|highest)') {
    throw 'Unsafe removal scope or machine-wide setup operation.'
}
# A halt before publication must leave at most an empty Incoming. The installer
# cannot distinguish an orphaned nst*.tmp in the install root from a user's file.
$temporary = [regex]::Matches($source, '(?im)^\s*GetTempFileName[^\r\n]*')
if ($temporary.Count -ne 1 -or $temporary[0].Value.Trim() -cne 'GetTempFileName $4 "$5"') {
    throw 'Keep the temporary inventory out of the installation tree.'
}
$last = -1
foreach ($step in 'InitPluginsDir', 'StrCpy $5 "$PLUGINSDIR"', 'StrCpy $5 "$LOCALAPPDATA\Temp"',
        '!insertmacro CheckDirectory "$5"', 'GetTempFileName $4', 'File "/oname=$4" "payload.ini"',
        'CreateDirectoryW(w "$INSTDIR\Incoming"', '!insertmacro MoveTree "$4" "$INSTDIR\Incoming\payload.ini"',
        'File /r "payload\*"', '!insertmacro MoveTree "$INSTDIR\Incoming" "${APP}"') {
    $position = $source.IndexOf($step, [StringComparison]::Ordinal)
    if ($position -le $last) { throw "Missing or out-of-order inventory step: $step" }
    $last = $position
}
if (!$source.Contains('MoveFileExW(w "${FROM}", w "${TO}", i 0)') -or
    $source -notmatch '(?s)failedInventory:\s*(?:;[^\r\n]*\s*)*!insertmacro Stop') {
    throw 'Inventory publication must refuse copies and replacement without cleaning an unverified destination.'
}

$temp = [IO.Directory]::CreateTempSubdirectory('spoke-direct-test-')
try {
    $dir = $temp.FullName
    $fixture = Join-Path $dir 'Spoke-win-x64.zip'
    $stage = Join-Path $dir 'stage'
    $pack = Join-Path $PSScriptRoot 'pack.ps1'
    $argsForBuild = @{
        Archive = $fixture
        Version = '1.0.0'
        Library = (Join-Path $stage 'spoke.dll')
        GoogleClientId = '000000000000-test.apps.googleusercontent.com'
        MicrosoftClientId = '11111111-1111-4111-8111-111111111111'
        Output = $dir
        MakeNSIS = $MakeNSIS
        SevenZip = $SevenZip
    }
    Assert-Rejected { & $pack @argsForBuild } 'Refusing to replace'
    $argsForBuild.Output = Join-Path $dir 'test output'
    $bad = $argsForBuild.Clone()
    $bad.Archive = Join-Path $dir 'Spoke-win-x64-development.zip'
    Assert-Rejected { & $pack @bad } 'audited distribution'
    $bad = $argsForBuild.Clone()
    $bad.GoogleClientId = 'unregistered'
    Assert-Rejected { & $pack @bad } 'Invalid Google'

    foreach ($path in 'CON.dll', 'fr/com1.dll', '../other.dll', 'other.dll:secret', 'fr\image.png',
            'file*.png', 'Spoke*.dll', 'odd$.dll', 'a=b.dll', 'APP.dll', 'app.dll/x.dll', 'FR/two.dll',
            'link.dll', 'SpokeProbe.dll', 'other.exe', 'x.pfx', 'payload.ini', 'Uninstall.exe', 'profile.sqlite') {
        $zip = [IO.Compression.ZipFile]::Open($fixture, 'Create')
        try {
            [void]$zip.CreateEntry('app.dll')
            [void]$zip.CreateEntry('fr/one.dll')
            $entry = $zip.CreateEntry($path)
            if ($path -eq 'link.dll') { $entry.ExternalAttributes = 0xa1ff0000 }
        } finally { $zip.Dispose() }
        Assert-Rejected { Expand-DirectArchive $fixture $stage } 'ZIP'
        if (Test-Path -LiteralPath $stage) { throw 'Extracted a rejected ZIP.' }
        Remove-Item -LiteralPath $fixture
    }
    $zip = [IO.Compression.ZipFile]::Open($fixture, 'Create')
    try {
        foreach ($path in 'fr/one.dll', 'fr/two.dll', 'SpokeMail.deps.json') {
            $writer = [IO.StreamWriter]::new($zip.CreateEntry($path).Open())
            try { $writer.Write('{"runtimeTarget":{"name":"net11/win-x64"},"libraries":{"SpokeMail/1.0.1":{}}}') }
            finally { $writer.Dispose() }
        }
    } finally { $zip.Dispose() }
    # PowerShell's location can differ from the process working directory.
    Push-Location -LiteralPath $dir
    try {
        if ((Expand-DirectArchive './Spoke-win-x64.zip' './stage') -ne 1) { throw 'Wrong installed size.' }
    } finally { Pop-Location }
    $inventory = Get-Content -LiteralPath (Join-Path $dir 'payload.ini')
    if (($inventory -join ',') -cne '[Spoke.x64.v1],Managed=1,[Files],fr\=1,fr\one.dll=1,fr\two.dll=1,SpokeMail.deps.json=1') {
        throw 'Wrong removal inventory.'
    }
    Assert-Rejected { & $pack @argsForBuild } 'Expected SpokeMail/1.0.0'
    if (Test-Path -LiteralPath $argsForBuild.Output) { throw 'Published a rejected build.' }
    Write-Output 'Direct installer version, registration, ZIP, inventory and output tests passed.'

    if ($Archive) {
        # The integration test takes its references from its input, so it can
        # exercise the compiler offline. Release builds use independent inputs.
        $reference = Join-Path $dir 'reference'
        [void](Expand-DirectArchive $Archive $reference)
        $assembly = Join-Path $reference 'SpokeMail.dll'
        $ids = Read-SpokeRegistration $assembly
        $argsForBuild.GoogleClientId = $ids.GoogleClientId
        $argsForBuild.MicrosoftClientId = $ids.MicrosoftClientId
        $argsForBuild.Library = Join-Path $reference 'spoke.dll'
        $argsForBuild.Version = [Diagnostics.FileVersionInfo]::GetVersionInfo($assembly).ProductVersion.Split('+')[0]
        Copy-Item -LiteralPath $Archive -Destination $fixture -Force
        & $pack @argsForBuild | Out-Null
        $verify = Join-Path $PSScriptRoot 'verify.ps1'
        & $verify -Archive $Archive -Output $argsForBuild.Output -SevenZip $SevenZip
        $extractor = (Get-Command $SevenZip -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
        Push-Location -LiteralPath $dir
        try {
            & $verify -Archive './Spoke-win-x64.zip' -Output './test output' -SevenZip $extractor
        } finally { Pop-Location }
        $portable = Join-Path $argsForBuild.Output 'Spoke-win-x64.zip'
        if ($Install) {
            $launchOptions = @{}
            if ($Launch) {
                if ($ids.GoogleClientId -cne '000000000000-spoke-test.apps.googleusercontent.com' -or
                    $ids.MicrosoftClientId -cne '11111111-1111-4111-8111-111111111111') {
                    throw 'Launch only the package with fictional registrations.'
                }
                $launchOptions.Portable = $portable
                # Only the setup built from this source is guaranteed to support /REOPEN.
                $launchOptions.CheckReopen = $true
            }
            & (Join-Path $PSScriptRoot 'test-install.ps1') -Setup (Join-Path $argsForBuild.Output 'Spoke-Setup.exe') -Reference $reference @launchOptions
        }
        Assert-Rejected { & $pack @argsForBuild } 'Refusing to replace'
        [IO.File]::AppendAllText($portable, 'changed')
        Assert-Rejected { & $verify -Archive $Archive -Output $argsForBuild.Output -SevenZip $SevenZip } 'portable ZIP changed'
    }
} finally { $temp.Delete($true) }
