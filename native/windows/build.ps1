[CmdletBinding()]
param(
    [string] $Library = (Join-Path $PSScriptRoot '../../target/release/spoke.dll'),
    [string] $GoogleClientId,
    [string] $MicrosoftClientId,
    [switch] $CompileOnly
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$desktop = Join-Path $PSScriptRoot 'Desktop/Spoke.Desktop.csproj'
$smoke = Join-Path $PSScriptRoot 'Smoke/Spoke.Smoke.csproj'

function Invoke-DotNet {
    & dotnet @args
    if ($LASTEXITCODE -ne 0) { throw "dotnet failed with exit code $LASTEXITCODE" }
}

if ($CompileOnly) {
    Invoke-DotNet run --project $smoke -c Release -- --contract-only
    Invoke-DotNet build $desktop -c Release '-p:WindowsAppSDKSelfContained=false' '-t:Compile'
    return
}
if (-not $IsWindows) { throw 'Packaging requires Windows x64 and PowerShell 7. Use -CompileOnly for source checks.' }
$libraryPath = (Resolve-Path -LiteralPath $Library).Path
Invoke-DotNet run --project $smoke -c Release -- $libraryPath

$properties = @("-p:SpokeLibrary=$libraryPath")
if ($GoogleClientId) {
    if ($GoogleClientId -notmatch '^[0-9]+-[a-zA-Z0-9_-]+\.apps\.googleusercontent\.com$') { throw 'Invalid Google public client ID.' }
    $properties += "-p:GoogleClientId=$GoogleClientId"
}
if ($MicrosoftClientId) {
    $properties += "-p:MicrosoftClientId=$([guid]::Parse($MicrosoftClientId))"
}
$output = Join-Path $PSScriptRoot 'Desktop/bin/package'
$folder = Join-Path $output ([guid]::NewGuid().ToString('N'))
$archive = Join-Path $output 'Spoke-win-x64.zip'
Invoke-DotNet publish $desktop -c Release -r win-x64 --self-contained true -o $folder @properties
foreach ($name in @('SpokeMail.exe', 'spoke.dll', 'Microsoft.UI.Xaml.dll')) {
    if (-not (Test-Path (Join-Path $folder $name) -PathType Leaf)) { throw "Missing $name" }
}
if ((Get-FileHash $libraryPath).Hash -ne (Get-FileHash (Join-Path $folder 'spoke.dll')).Hash) {
    throw 'The packaged native library differs from the tested build.'
}
Compress-Archive -Path (Join-Path $folder '*') -DestinationPath $archive -Force
Write-Output $archive
