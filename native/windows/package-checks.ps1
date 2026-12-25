# Shared preflight for the build and for a previously created ZIP.
function Assert-SpokeRegistration([string] $GoogleClientId, [string] $MicrosoftClientId, [bool] $Distribution) {
    if ($Distribution) {
        if (-not $GoogleClientId -or -not $MicrosoftClientId) { throw 'Both public OAuth client IDs are required for distribution.' }
    }
    if ($GoogleClientId -and ($GoogleClientId.Length -gt 256 -or $GoogleClientId -cnotmatch '\A[0-9]+-[a-zA-Z0-9_-]+\.apps\.googleusercontent\.com\z')) {
        throw 'Invalid Google public client ID.'
    }
    if ($MicrosoftClientId -and ($MicrosoftClientId -notmatch '\A[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\z' -or [guid]$MicrosoftClientId -eq [guid]::Empty)) {
        throw 'Invalid Microsoft public client ID.'
    }
}

function Get-SpokeArchiveName([bool] $Distribution) {
    if ($Distribution) { return 'Spoke-win-x64' }
    return 'Spoke-win-x64-development'
}

function Assert-SpokeEngine([string] $text) {
    if (-not $text.Contains('spoke.v1.mail') -or $text.Contains('benchmarkSeed') -or $text.Contains('synthetic-probe-client')) { throw "Use the ordinary engine when packaging Spoke." }
    $client = (Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'Binding') -Filter *.cs | ForEach-Object { Get-Content -LiteralPath $_.FullName -Raw }) -join "`n"
    $calls = @([regex]::Matches($client, '\bop\s*=\s*"(\w+)"') | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
    if ($calls.Count -eq 0) { throw 'No mail operations found in the Windows binding.' }
    $unknown = @($calls + 'tracking_choices' | Where-Object { -not $text.Contains($_) })
    if ($unknown.Count -gt 0) { throw "The mail engine is older than this client. Build it again. It does not know $($unknown -join ', ')." }
}

function Read-SpokeRegistration([string] $Path) {
    if (-not ('SpokePackageMetadata' -as [type])) {
        Add-Type -LiteralPath (Join-Path $PSScriptRoot 'PackageMetadata.cs') -ReferencedAssemblies System.Reflection.Metadata,System.Collections.Immutable,System.Collections
    }
    $metadata = [SpokePackageMetadata]::Read($Path)
    if (-not $metadata.ContainsKey('GoogleClientId') -or -not $metadata.ContainsKey('MicrosoftClientId')) {
        throw 'Missing Spoke registration metadata.'
    }
    return $metadata
}
