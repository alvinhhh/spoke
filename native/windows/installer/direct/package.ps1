. (Join-Path $PSScriptRoot '../package.ps1')
. (Join-Path $PSScriptRoot '../../package-checks.ps1')

function Assert-DirectVersion([string] $Version) {
    if ($Version -cnotmatch '\A1(\.(0|[1-9][0-9]{0,4})){2}\z' -or
        @($Version.Split('.') | Where-Object { [int]$_ -gt 65535 }).Count) {
        throw 'Use a stable 1.minor.patch version with components at most 65535.'
    }
}

function Expand-DirectArchive([string] $Archive, [string] $Folder) {
    $Archive = (Resolve-Path -LiteralPath $Archive).ProviderPath
    $Folder = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Folder)
    # Only literal Windows paths that also work as INI keys. Exclude NTFS
    # aliases, device names, links and mixed-case directory collisions.
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    $paths = @{}
    $size = 0L
    try {
        foreach ($entry in $zip.Entries) {
            $name = $entry.FullName
            if ($name -cnotmatch '\A[A-Za-z0-9_+./-]{1,150}\z' -or
                $name -match '(^|/)(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])([./]|$)' -or
                ($entry.ExternalAttributes -band 0x400) -or
                ($entry.ExternalAttributes -band 0xf0000000L) -eq 0xa0000000L) {
                throw "Unsafe ZIP entry: $name"
            }
            $prefix = ''
            foreach ($part in $name.Split('/')) {
                $prefix += $part
                $key = if ($prefix -ceq $name) { $prefix } else { "$prefix/" }
                if ($paths.ContainsKey($prefix) -and $paths[$prefix] -cne $key) {
                    throw "Conflicting ZIP paths: $name"
                }
                $paths[$prefix] = $key
                $prefix += '/'
            }
            $size += $entry.Length
        }
    } finally { $zip.Dispose() }
    # Apply the same allowlist and duplicate checks as the MSIX packager.
    Expand-SpokeArchive $Archive $Folder
    # Cleanup enumerates actual children and looks them up here. It never
    # interprets strings read from disk as paths to delete.
    $keys = $paths.Values | Sort-Object | ForEach-Object { $_.Replace('/', '\') + '=1' }
    $lines = @('[Spoke.x64.v1]', 'Managed=1', '[Files]') + $keys + ''
    [IO.File]::WriteAllText((Join-Path (Split-Path $Folder) 'payload.ini'),
        ($lines -join "`r`n"), [Text.Encoding]::ASCII)
    return [int][Math]::Ceiling($size / 1024)
}

function Assert-DirectPayload([string] $Folder, [string] $Version) {
    $deps = Get-Content -LiteralPath (Join-Path $Folder 'SpokeMail.deps.json') -Raw | ConvertFrom-Json -AsHashtable
    if (!$deps.runtimeTarget.name.EndsWith('/win-x64') -or !$deps.libraries.ContainsKey("SpokeMail/$Version")) {
        throw "Expected SpokeMail/$Version for win-x64 in the dependency manifest."
    }
    $assembly = [Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $Folder 'SpokeMail.dll'))
    if ($assembly.FileVersion -cne "$Version.0" -or $assembly.ProductVersion.Split('+')[0] -cne $Version) {
        throw "Expected SpokeMail.dll version $Version."
    }
}
