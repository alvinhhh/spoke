#Requires -Version 7.4
# Seal only the two programs exercised by the Windows job. Package registrations stay local.
[CmdletBinding(DefaultParameterSetName = 'Export')]
param(
    [Parameter(Mandatory, ParameterSetName='Export')] [string] $Folder,
    [Parameter(Mandatory, ParameterSetName='Export')] [ValidatePattern('^[0-9a-f]{40}$')] [string] $Commit,
    [Parameter(Mandatory)] [string] $Recipient,
    [Parameter(Mandatory, ParameterSetName='Export')] [string] $Output,
    [Parameter(Mandatory, ParameterSetName='Check')] [switch] $CheckRecipient
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (!$CheckRecipient -and (Test-Path -LiteralPath $Output)) { throw 'Choose a new output file.' }
$openssl = if ($IsWindows) {
    Join-Path $env:ProgramFiles 'Git/usr/bin/openssl.exe'
} else {
    (Get-Command openssl -CommandType Application | Select-Object -First 1).Source
}

$work = [IO.Directory]::CreateTempSubdirectory('spoke-engine-').FullName
try {
    $pem = Join-Path $work 'recipient.pem'
    $der = [Convert]::FromBase64String($Recipient)
    if ([Security.Cryptography.X509Certificates.X509Certificate2]::GetCertContentType($der) -ne 'Cert') {
        throw 'Supply one public DER certificate.'
    }
    $cert = [Security.Cryptography.X509Certificates.X509Certificate2]::new($der)
    try {
        if ($cert.HasPrivateKey -or
            [Convert]::ToBase64String($cert.RawData) -cne [Convert]::ToBase64String($der)) {
            throw 'Supply one public DER certificate.'
        }
        $key = [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPublicKey($cert)
        try {
            if (!$key -or $key.KeySize -lt 3072) { throw 'Use an RSA recipient with at least 3072 bits.' }
        } finally {
            if ($key) { $key.Dispose() }
        }
        [IO.File]::WriteAllText($pem, $cert.ExportCertificatePem())
    } finally {
        $cert.Dispose()
    }

    if ($CheckRecipient) {
        & $openssl version
        if ($LASTEXITCODE -ne 0) { throw 'OpenSSL unavailable.' }
        return
    }
    $files = Join-Path $work 'engine'
    $null = New-Item -ItemType Directory -Path $files
    [IO.File]::WriteAllText((Join-Path $files 'SOURCE'), "$Commit`n")
    foreach ($name in 'spoke.dll', 'spoke-handoff.exe') {
        $path = Join-Path $Folder $name
        Copy-Item -LiteralPath $path -Destination $files
        $hash = (Get-FileHash -LiteralPath (Join-Path $files $name) -Algorithm SHA256).Hash
        Write-Output "$hash  $name"
    }
    $bundle = Join-Path $work 'engine.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($files, $bundle)
    $sealed = Join-Path $work 'engine.cms'
    & $openssl cms -encrypt -binary -aes-256-gcm -outform DER -in $bundle -out $sealed -recip $pem -keyopt rsa_padding_mode:oaep -keyopt rsa_oaep_md:sha256
    if ($LASTEXITCODE -ne 0 -or (Get-Item -LiteralPath $sealed).Length -eq 0) { throw 'Could not encrypt the engine.' }
    [IO.File]::Copy($sealed, $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output))
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
