# Common checks for the offline preflight and the Windows SDK build.
function New-SpokeManifest([string] $IdentityName, [string] $Publisher, [string] $PublisherDisplayName, [string] $Version) {
    if ($IdentityName -cnotmatch '\A[A-Za-z0-9.-]{3,50}\z' -or $IdentityName.EndsWith('.') -or
        $IdentityName -match '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|$)') {
        throw 'Invalid MSIX package name.'
    }
    if ($Version -cnotmatch '\A[1-9][0-9]{0,4}(\.(0|[1-9][0-9]{0,4})){2}\.0\z' -or
        @($Version.Split('.') | Where-Object { [int]$_ -gt 65535 }).Count) {
        throw 'Use major.minor.build.0 with a positive major version and each component at most 65535.'
    }
    if ($Publisher.Length -gt 8192 -or $Publisher -match '\p{Cc}|2\.25\.311729368913984317654407730594956997722' -or
        $Publisher -notmatch '(^|,\s*)CN=[^,\s]' -or $Publisher -cne $Publisher.Trim()) {
        throw 'Use the public certificate subject or Partner Center publisher, including CN=.'
    }
    $subject = [Security.Cryptography.X509Certificates.X500DistinguishedName]::new($Publisher)
    $commonName = @($subject.EnumerateRelativeDistinguishedNames() |
        Where-Object { -not $_.HasMultipleElements -and $_.GetSingleElementType().Value -eq '2.5.4.3' })
    if ($commonName.Count -ne 1 -or [string]::IsNullOrWhiteSpace($commonName[0].GetSingleElementValue())) {
        throw 'Use one nonempty publisher common name.'
    }
    if ([string]::IsNullOrWhiteSpace($PublisherDisplayName) -or $PublisherDisplayName.Length -gt 256 -or
        $PublisherDisplayName -match '\p{Cc}|^ms-resource:' -or $PublisherDisplayName -cne $PublisherDisplayName.Trim()) {
        throw 'Enter the publisher display name as plain text.'
    }

    $manifest = [xml] (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'AppxManifest.xml') -Raw)
    $manifest.Package.Identity.Name = $IdentityName
    $manifest.Package.Identity.Publisher = $Publisher
    $manifest.Package.Identity.Version = $Version
    $manifest.Package.Properties.PublisherDisplayName = $PublisherDisplayName
    return $manifest
}

function Expand-SpokeArchive([string] $Archive, [string] $Folder) {
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($entry in $zip.Entries) {
            $path = $entry.FullName
            if ($path -match '[\\:\p{Cc}]|(^|/)(\.|/)|[. ](/|$)|^SpokeAssets/' -or -not $seen.Add($path)) {
                throw "Unsafe or duplicate ZIP path: $path"
            }
            if ($path -match 'benchmark|synthetic-probe|Spoke[.-]?(Probe|Smoke|Fixture|Sample)|(^|/)Debug/' -or
                ($path -notin 'Spoke.ico', 'SpokeMail.deps.json', 'SpokeMail.runtimeconfig.json', 'ThirdPartyNotices.txt',
                               'SpokeMail.exe', 'spoke-handoff.exe', 'createdump.exe', 'RestartAgent.exe',
                               'Microsoft.UI.Xaml/Assets/map.html' -and
                $path -notmatch '^workloads(\.[a-z0-9]+)?\.json$' -and
                $path -notmatch '\.(dll|pri|xbf|winmd|mui|png)\z')) {
                throw "Unexpected file in Windows ZIP: $path"
            }
        }
        [IO.Compression.ZipFileExtensions]::ExtractToDirectory($zip, $Folder)
    } finally { $zip.Dispose() }
}

function Get-SpokeHashes([string] $Folder) {
    $hashes = @{}
    foreach ($file in Get-ChildItem -LiteralPath $Folder -File -Force -Recurse) {
        $name = [IO.Path]::GetRelativePath($Folder, $file.FullName).Replace('\', '/')
        if ($name -in 'AppxBlockMap.xml', '[Content_Types].xml', 'AppxMetadata/CodeIntegrity.cat') { continue }
        $hashes.Add($name, (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash)
    }
    return $hashes
}

function Assert-SpokePayload([hashtable] $Expected, [string] $Folder) {
    $actual = Get-SpokeHashes $Folder
    foreach ($name in $Expected.Keys) {
        if ($Expected[$name] -ne $actual[$name]) { throw "Missing or changed MSIX file: $name" }
    }
    if ($Expected.Count -ne $actual.Count) { throw 'Unexpected extra files in MSIX.' }
}
