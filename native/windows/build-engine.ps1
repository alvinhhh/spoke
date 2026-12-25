#Requires -Version 7.4
# Build a Windows x64 engine and its desktop handoff executable from this checkout.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $IsWindows) { throw 'For a cross-build use scripts/build-rust.sh windows.' }
$previous = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location -LiteralPath (Join-Path $PSScriptRoot '../..')
try {
    # Target the application explicitly. The host's build scripts and proc macros
    # need their normal runtime even when the application links the CRT statically.
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        '--remap-path-prefix=' + $PWD.Path + '=/source'
        '--remap-path-prefix=' + $HOME + '=/home/build'
        '-Ctarget-feature=+crt-static'
    ) -join [char]31
    & cargo build --locked --release --target x86_64-pc-windows-msvc --target-dir target -p spoke-bridge -p spoke-handoff
    if ($LASTEXITCODE -ne 0) { throw "The Windows engine build failed ($LASTEXITCODE)." }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previous
    Pop-Location
}
