#Requires -Version 7.4
[CmdletBinding()]
param(
    [switch] $BuildOnly,
    [string] $GoogleClientId = $env:SPOKE_GOOGLE_CLIENT_ID,
    [string] $MicrosoftClientId = $env:SPOKE_MICROSOFT_CLIENT_ID
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not [OperatingSystem]::IsWindowsVersionAtLeast(10, 0, 19041) -or
    [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
    throw 'Spoke requires x64 Windows 10 version 2004 or later.'
}

function Assert-SpokeClosed {
    if (Get-Process -Name SpokeMail -ErrorAction SilentlyContinue) {
        throw 'Close Spoke before rebuilding the desktop app.'
    }
}

Assert-SpokeClosed
& (Join-Path $PSScriptRoot 'build-engine.ps1')
& (Join-Path $PSScriptRoot 'build.ps1') -LocalApp -GoogleClientId $GoogleClientId -MicrosoftClientId $MicrosoftClientId
if (-not $BuildOnly) {
    $app = Join-Path $PSScriptRoot 'Desktop/bin/package/local'
    Assert-SpokeClosed
    Start-Process -FilePath (Join-Path $app 'SpokeMail.exe') -WorkingDirectory $app
}
