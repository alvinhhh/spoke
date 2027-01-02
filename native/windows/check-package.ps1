# Checks an unpacked package on any system: the files are complete, belong together and can find each other.
# It does not show that the app works. Only starting it on Windows does.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Folder,
    # The engine that was meant to go into the package.
    [Parameter(Mandatory)] [string] $Library,
    [switch] $Distribution,
    [string] $GoogleClientId,
    [string] $MicrosoftClientId
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'package-checks.ps1')
Assert-SpokeRegistration $GoogleClientId $MicrosoftClientId $Distribution.IsPresent

$problems = [Collections.Generic.List[string]]::new()
function Test-Package([bool] $Condition, [string] $Problem) { if (-not $Condition) { $problems.Add($Problem) } }

# Text that can be searched for ASCII and for UTF-16 at any offset.
function Read-Raw([string] $Path) { [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Path)) }
function ConvertTo-Wide([string] $Text) { [Text.Encoding]::Latin1.GetString([Text.Encoding]::Unicode.GetBytes($Text)) }

# Processor, window type and the names a Windows program or library imports and exports.
function Read-Program([string] $Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $headers = [Reflection.PortableExecutable.PEReader]::new([IO.MemoryStream]::new($bytes)).PEHeaders
    $at = {
        param([int] $Address)
        $section = $headers.SectionHeaders[$headers.GetContainingSectionIndex($Address)]
        $Address - $section.VirtualAddress + $section.PointerToRawData
    }
    $name = {
        param([int] $Address)
        $start = & $at $Address
        [Text.Encoding]::ASCII.GetString($bytes, $start, [Array]::IndexOf($bytes, [byte] 0, $start) - $start)
    }
    $number = { param([int] $Offset) [BitConverter]::ToInt32($bytes, $Offset) }
    $imports = if ($headers.PEHeader.ImportTableDirectory.Size -gt 0) {
        for ($entry = & $at $headers.PEHeader.ImportTableDirectory.RelativeVirtualAddress; & $number ($entry + 12); $entry += 20) {
            & $name (& $number ($entry + 12))
        }
    }
    $exports = if ($headers.PEHeader.ExportTableDirectory.Size -gt 0) {
        $table = & $at $headers.PEHeader.ExportTableDirectory.RelativeVirtualAddress
        $names = & $at (& $number ($table + 32))
        for ($i = 0; $i -lt (& $number ($table + 24)); $i++) { & $name (& $number ($names + 4 * $i)) }
    }
    @{ Machine = $headers.CoffHeader.Machine; Subsystem = $headers.PEHeader.Subsystem; Imports = @($imports); Exports = @($exports) }
}

$Folder = (Resolve-Path -LiteralPath $Folder).Path
$present = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($file in Get-ChildItem -LiteralPath $Folder -File) { [void] $present.Add($file.Name) }
foreach ($required in 'Spoke.ico', 'SpokeMail.exe', 'SpokeMail.dll', 'SpokeMail.deps.json', 'SpokeMail.runtimeconfig.json', 'Spoke.Binding.dll', 'spoke.dll', 'spoke-handoff.exe', 'ThirdPartyNotices.txt',
    'coreclr.dll', 'hostfxr.dll', 'hostpolicy.dll', 'Microsoft.UI.Xaml.dll', 'Microsoft.UI.Xaml.Controls.dll', 'resources.pri') {
    Test-Package $present.Contains($required) "$required is missing."
}
if ($problems.Count -gt 0) { throw ($problems -join "`n") }

# Everything .NET will look for.
$targets = (Get-Content -Raw (Join-Path $Folder 'SpokeMail.deps.json') | ConvertFrom-Json -AsHashtable)['targets']
foreach ($part in $targets.Values.Values) {
    foreach ($kind in 'runtime', 'native') {
        if (-not $part.ContainsKey($kind)) { continue }
        foreach ($asset in $part[$kind].Keys) {
            $file = Split-Path -Leaf $asset
            Test-Package $present.Contains($file) "$file is listed in SpokeMail.deps.json but missing."
        }
    }
}

# The engine is the tested one, answers the calls of the binding and needs nothing that Windows does not have.
$icon = Join-Path $Folder 'Spoke.ico'
Test-Package ((Get-FileHash -LiteralPath $icon).Hash -eq (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot 'Desktop/Spoke.ico')).Hash) 'The application icon is out of date.'
$enginePath = Join-Path $Folder 'spoke.dll'
Test-Package ((Get-FileHash -LiteralPath $enginePath).Hash -eq (Get-FileHash -LiteralPath $Library).Hash) 'spoke.dll differs from the engine that was meant to be packaged.'
$engine = Read-Program $enginePath
Test-Package ($engine.Machine -eq 'Amd64') "spoke.dll is for $($engine.Machine), not for x64."
$engineContents = Read-Raw $enginePath
Assert-SpokeEngine $engineContents
$metadata = Read-SpokeRegistration (Join-Path $Folder 'SpokeMail.dll')
Assert-SpokeRegistration $metadata['GoogleClientId'] $metadata['MicrosoftClientId'] $Distribution.IsPresent
if ($PSBoundParameters.ContainsKey('GoogleClientId')) {
    Test-Package ($metadata['GoogleClientId'] -ceq $GoogleClientId) 'Unexpected Google client ID in the package.'
}
if ($PSBoundParameters.ContainsKey('MicrosoftClientId')) {
    Test-Package ($metadata['MicrosoftClientId'] -eq $MicrosoftClientId) 'Unexpected Microsoft client ID in the package.'
}
foreach ($export in 'spoke_build', 'spoke_updates', 'spoke_open', 'spoke_open_with_status', 'spoke_call', 'spoke_cancel', 'spoke_close', 'spoke_free') {
    Test-Package ($engine.Exports -ccontains $export) "spoke.dll does not export $export."
}
$windows = 'advapi32', 'bcrypt', 'bcryptprimitives', 'combase', 'crypt32', 'dbghelp', 'iphlpapi', 'kernel32', 'msvcrt', 'ncrypt', 'ntdll', 'ole32',
    'oleaut32', 'psapi', 'rpcrt4', 'secur32', 'shell32', 'shlwapi', 'user32', 'userenv', 'version', 'winhttp', 'ws2_32'
$connector = Join-Path $Folder 'spoke-handoff.exe'
$sourceConnector = Join-Path (Split-Path -Parent (Resolve-Path -LiteralPath $Library).Path) 'spoke-handoff.exe'
Test-Package ((Get-FileHash -LiteralPath $connector).Hash -eq (Get-FileHash -LiteralPath $sourceConnector).Hash) 'Unexpected handoff executable.'
$helper = Read-Program $connector
Test-Package ($helper.Machine -eq 'Amd64') 'spoke-handoff.exe is not for x64.'
foreach ($import in @($engine.Imports + $helper.Imports) | Sort-Object -Unique) {
    $known = $import -like 'api-ms-win-*' -or $windows -contains [IO.Path]::GetFileNameWithoutExtension($import) -or $present.Contains($import)
    Test-Package $known "Missing Windows dependency $import."
}

# Without the shared runtime, the manifest inside the program tells Windows which file holds each WinUI class.
$programPath = Join-Path $Folder 'SpokeMail.exe'
$program = Read-Program $programPath
Test-Package ($program.Machine -eq 'Amd64') "SpokeMail.exe is for $($program.Machine), not for x64."
Test-Package ($program.Subsystem -eq 'WindowsGui') 'SpokeMail.exe would open a console window.'
$text = [Text.Encoding]::UTF8.GetString([IO.File]::ReadAllBytes($programPath))
$start = $text.IndexOf('<assembly', [StringComparison]::Ordinal)
$end = $text.IndexOf('</assembly>', [Math]::Max($start, 0), [StringComparison]::Ordinal)
if ($start -lt 0 -or $end -lt 0) { $problems.Add('SpokeMail.exe has no manifest.') }
else {
    $parts = ([xml] $text.Substring($start, $end + 11 - $start)).DocumentElement.ChildNodes
    $files = @($parts | Where-Object LocalName -EQ 'file')
    foreach ($file in $files) { Test-Package $present.Contains($file.GetAttribute('name')) "The manifest names $($file.GetAttribute('name')), which is missing." }
    $classes = @($files | ForEach-Object ChildNodes | Where-Object LocalName -EQ 'activatableClass' | ForEach-Object { $_.GetAttribute('name') })
    foreach ($class in 'Microsoft.UI.Xaml.Application', 'Microsoft.UI.Xaml.Controls.XamlControlsResources', 'Microsoft.UI.Windowing.AppWindow') {
        Test-Package ($classes -ccontains $class) "The manifest does not register $class."
    }
    Test-Package ($text.Contains('PerMonitorV2')) "The manifest lacks the app's own settings."
}

# WinUI's styles come from resources.pri. Every name the app takes from there has to exist.
$source = Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'Desktop') -Filter *.cs | ForEach-Object { Get-Content -Raw -LiteralPath $_ } | Join-String
$own = [regex]::Matches($source, 'x:Key="(\w+)"') | ForEach-Object { $_.Groups[1].Value }
$used = [regex]::Matches($source, '\{(?:Static|Theme)Resource (\w+)\}|\w*Resources\["(\w+)"\]|"(\w+TextBlockStyle|\w+ButtonStyle|\w+DialogStyle)"') |
    ForEach-Object { $_.Groups[1].Value + $_.Groups[2].Value + $_.Groups[3].Value } | Sort-Object -Unique | Where-Object { $own -cnotcontains $_ }
$styles = Read-Raw (Join-Path $Folder 'resources.pri')
foreach ($name in $used) { Test-Package $styles.Contains((ConvertTo-Wide $name)) "resources.pri has no $name." }

# Nothing in the app's own files should tell where it was built.
$user = [Environment]::GetFolderPath('UserProfile')
foreach ($file in 'SpokeMail.exe', 'SpokeMail.dll', 'Spoke.Binding.dll', 'SpokeMail.deps.json', 'SpokeMail.runtimeconfig.json', 'spoke-handoff.exe', 'spoke.dll') {
    $raw = Read-Raw (Join-Path $Folder $file)
    Test-Package (-not $raw.Contains($user) -and -not $raw.Contains((ConvertTo-Wide $user))) "$file contains a path from this computer."
}

if ($problems.Count -gt 0) { throw ($problems -join "`n") }
Write-Output "$($present.Count) files are complete and match: engine, program manifest, $($files.Count) registered files, $($used.Count) WinUI resources."
