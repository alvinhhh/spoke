#Requires -Version 7.4
# Only run on a disposable hosted Windows runner. Do not launch the mail client.
[CmdletBinding()]
param([Parameter(Mandatory)] [string] $Setup, [Parameter(Mandatory)] [string] $Reference)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    ![Environment]::Is64BitProcess) {
    throw 'The installation test requires an isolated GitHub-hosted Windows runner.'
}
$root = Join-Path $env:LOCALAPPDATA 'Programs\Spoke'
$profileDir = Join-Path $env:LOCALAPPDATA 'SpokeMail'
$app = Join-Path $root 'App'
$exe = Join-Path $app 'SpokeMail.exe'
$start = Join-Path ([Environment]::GetFolderPath('Programs')) 'Spoke.lnk'
$desktop = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Spoke.lnk'
$registration = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Spoke'
$expected = (Get-FileHash -LiteralPath (Join-Path $Reference 'SpokeMail.exe')).Hash
$version = [Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $Reference 'SpokeMail.dll')).ProductVersion.Split('+')[0]

function Assert-Absent([string[]] $Paths) {
    foreach ($path in $Paths) {
        if (Test-Path -LiteralPath $path) { throw "Expected no item at $path." }
    }
}
function Invoke-Installer([string] $File, [int] $Status = 0, [string] $Arguments = '/S') {
    $process = Start-Process -FilePath $File -ArgumentList $Arguments -PassThru
    if (!$process.WaitForExit(150000)) { throw "Timeout waiting for $File." }
    if ($process.ExitCode -ne $Status) { throw "Expected $Status from $File, got $($process.ExitCode)." }
}
function Assert-Installed {
    if ((Get-FileHash -LiteralPath $exe).Hash -ne $expected) { throw 'Wrong installed executable.' }
    $entry = Get-ItemProperty -LiteralPath $registration
    if ($entry.DisplayVersion -ne $version -or $entry.InstallLocation -ne $app -or
        $entry.UninstallString -ne ('"{0}\Uninstall.exe"' -f $app)) { throw 'Wrong Installed apps entry.' }
    foreach ($path in $start, $desktop) {
        if ($shell.CreateShortcut($path).TargetPath -ne $exe) { throw "Wrong shortcut at $path." }
    }
    Assert-Absent @("$root\Incoming", "$root\Previous")
}
Assert-Absent @($root, $profileDir, $start, $desktop, $registration)
$shell = New-Object -ComObject WScript.Shell
$work = [IO.Directory]::CreateTempSubdirectory('spoke-setup-')
try {
    [void][IO.Directory]::CreateDirectory($profileDir)
    $sentinel = Join-Path $profileDir 'preserve.txt'
    [IO.File]::WriteAllText($sentinel, 'retained')
    $unrelated = Join-Path $work.FullName 'unrelated'
    Invoke-Installer $Setup 0 "/S /D=$unrelated"
    Assert-Absent @($unrelated)
    Assert-Installed

    $locked = [IO.File]::Open($exe, 'Open', 'Read', 'None')
    try { Invoke-Installer $Setup 2 } finally { $locked.Dispose() }
    Assert-Installed
    Set-ItemProperty -LiteralPath $registration -Name DisplayVersion -Value '2.0.0'
    Invoke-Installer $Setup 2
    if ((Get-ItemProperty -LiteralPath $registration).DisplayVersion -ne '2.0.0') { throw 'Downgrade accepted.' }

    # An interrupted update may leave the original payload in Previous.
    Set-ItemProperty -LiteralPath $registration -Name DisplayVersion -Value '0.9.0'
    [IO.Directory]::Move($app, "$root\Previous")
    Invoke-Installer $Setup
    Assert-Installed
    [IO.File]::Delete($exe)
    Invoke-Installer $Setup
    Assert-Installed

    $link = $shell.CreateShortcut($desktop)
    $link.TargetPath = "$env:WINDIR\System32\notepad.exe"
    $link.Save()
    Invoke-Installer $Setup 2
    # Run a copy so the setup directory is deletable, like NSIS's own temporary copy.
    $uninstaller = Join-Path $work.FullName 'Remove.exe'
    Copy-Item -LiteralPath "$app\Uninstall.exe" -Destination $uninstaller
    Invoke-Installer $uninstaller 0 "/S _?=$app"
    Assert-Absent @($root, $start, $registration)
    if ($shell.CreateShortcut($desktop).TargetPath -ne $link.TargetPath) { throw 'Replacement shortcut changed.' }
    if ([IO.File]::ReadAllText($sentinel) -cne 'retained') { throw 'Mail profile changed.' }
    [IO.File]::Delete($desktop)
    [IO.File]::Delete($sentinel)
    [IO.Directory]::Delete($profileDir)
    Write-Output 'Install, lock protection, downgrade refusal, recovery, repair and uninstall passed.'
} finally { $work.Delete($true) }
