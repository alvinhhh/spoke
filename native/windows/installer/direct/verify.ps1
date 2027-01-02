#Requires -Version 7.4
# Compare the finished pair offline, without executing any Windows program.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Archive,
    [Parameter(Mandatory)] [string] $Output,
    [string] $SevenZip = $(if ($IsWindows) { '7z' } else { '7zz' })
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Assert-SetupResources([string] $Path, [string] $Version) {
    $stream = [IO.File]::OpenRead($Path)
    try {
        $pe = [Reflection.PortableExecutable.PEReader]::new($stream)
        try {
            $header = $pe.PEHeaders.PEHeader
            $table = $header.ResourceTableDirectory
            $section = $pe.GetSectionData($table.RelativeVirtualAddress)
            $data = [Text.Encoding]::Latin1.GetString([byte[]]$section.GetContent(0, $table.Size))
            $wide = [Text.Encoding]::Latin1.GetString([Text.Encoding]::Unicode.GetBytes("$Version`0"))
            if ($header.Subsystem -ne 'WindowsGui' -or !$data.Contains($wide) -or
                $data -cnotmatch '<requestedExecutionLevel\s+level="asInvoker"\s+uiAccess="false"\s*/>') {
                throw "Expected a per-user GUI executable with version $Version at $Path."
            }
        } finally { $pe.Dispose() }
    } finally { $stream.Dispose() }
}

# Resolve once so PowerShell, 7-Zip and .NET all inspect the same files after Set-Location.
$Archive = (Resolve-Path -LiteralPath $Archive).ProviderPath
$Output = (Resolve-Path -LiteralPath $Output).ProviderPath
$original = (Get-FileHash -LiteralPath $Archive).Hash
$portable = Join-Path $Output 'Spoke-win-x64.zip'
if ((Get-FileHash -LiteralPath $portable).Hash -ne $original) { throw 'The portable ZIP changed.' }
$setup = Join-Path $Output 'Spoke-Setup.exe'
$work = [IO.Directory]::CreateTempSubdirectory('spoke-inspect-')
try {
    & $SevenZip x -y "-o$($work.FullName)" $setup | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Cannot extract the NSIS setup file.' }
    # The installer includes this plugin in addition to the portable files.
    $plugin = Join-Path $work.FullName '$PLUGINSDIR/System.dll'
    if ((Get-FileHash -LiteralPath $plugin).Hash -ne '1556ee1bf1cb477124e1269b534ed81653ba71994dab7903ee3782b75acc2810') {
        throw 'The System.dll plugin differs from the NSIS 3.13 bundle.'
    }
    $folder = Join-Path $work.FullName 'Incoming'
    $version = [Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $folder 'SpokeMail.dll')).FileVersion
    Assert-SetupResources $setup $version
    Assert-SetupResources (Join-Path $folder 'Uninstall.exe') $version

    $expected = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    $keys = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        foreach ($entry in $zip.Entries) {
            $stream = $entry.Open()
            try { $expected.Add($entry.FullName, (Get-FileHash -InputStream $stream).Hash) }
            finally { $stream.Dispose() }
            $name = $entry.FullName.Replace('/', '\')
            [void]$keys.Add("$name=1")
            while ($name.Contains('\')) {
                $name = $name.Substring(0, $name.LastIndexOf('\'))
                [void]$keys.Add("$name\=1")
            }
        }
    } finally { $zip.Dispose() }

    # Setup extracts to the temp file in $4 before moving it to Incoming\payload.ini.
    # An offline NSIS reader sees the variable name, not its runtime value.
    $inventory = Get-Content -LiteralPath (Join-Path $work.FullName '$4')
    if (($inventory[0..2] -join ',') -cne '[Spoke.x64.v1],Managed=1,[Files]' -or
        $inventory.Length -ne $keys.Count + 3 -or !$keys.SetEquals([string[]]$inventory[3..($inventory.Length - 1)])) {
        throw 'The removal inventory does not match the ZIP.'
    }
    $count = $expected.Count
    foreach ($file in Get-ChildItem -LiteralPath $work.FullName -File -Recurse -Force) {
        $path = [IO.Path]::GetRelativePath($work.FullName, $file.FullName).Replace('\','/')
        if ($path -cin '$PLUGINSDIR/System.dll', 'Incoming/Uninstall.exe', '$4') { continue }
        $name = $path -creplace '^Incoming/', ''
        if (!$path.StartsWith('Incoming/') -or !$expected.ContainsKey($name) -or
            $expected[$name] -ne (Get-FileHash -LiteralPath $file.FullName).Hash) {
            throw "Unexpected or changed setup file: $path"
        }
        [void]$expected.Remove($name)
    }
    if ($expected.Count) { throw "Missing setup files: $($expected.Keys -join ', ')" }
    Write-Output "Verified $count payload files, NSIS plugin, removal inventory, setup and uninstall manifests, and portable ZIP SHA-256 $original."
} finally { $work.Delete($true) }
