#Requires -Version 7.4
# Only run on a disposable hosted Windows runner. The optional walkthrough requires an empty profile.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Setup,
    [Parameter(Mandatory)] [string] $Reference,
    [string] $Portable,
    [switch] $CheckReopen
)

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
# The desktop walkthrough can leave a synthetic mail profile on this runner.
# Compare names and contents without printing either in the build log.
function Get-ProfileState {
    $entries = Get-ChildItem -LiteralPath $profileDir -Recurse -Force | Sort-Object FullName
    return (@(foreach ($entry in $entries) {
        $name = [IO.Path]::GetRelativePath($profileDir, $entry.FullName)
        if ($entry.PSIsContainer) { "directory $name" }
        else { "$((Get-FileHash -LiteralPath $entry.FullName).Hash) $name" }
    }) -join [char]0)
}
function Assert-Profile {
    if ((Get-ProfileState) -cne $profileState) { throw 'Setup changed the mail profile.' }
}
function Invoke-Installer([string] $File, [int] $Status = 0, [string] $Arguments = '/S', [string] $TempFolder) {
    $call = "test-install.ps1:$($MyInvocation.ScriptLineNumber)"
    Write-Output "$call $(Split-Path -Leaf $File) expecting exit code $Status"
    $options = @{}
    if ($TempFolder) { $options.Environment = @{ TMP = $TempFolder; TEMP = $TempFolder } }
    $process = Start-Process -FilePath $File -ArgumentList $Arguments -PassThru @options
    $null = $process.Handle
    if (!$process.WaitForExit(150000)) { throw "$call timed out waiting for $File." }
    if ($process.ExitCode -ne $Status) { throw "$call expected $Status from $File, got $($process.ExitCode)." }
}
function Assert-Installed {
    Assert-Profile
    if ((Get-FileHash -LiteralPath $exe).Hash -ne $expected) { throw 'Wrong installed executable.' }
    $entry = Get-ItemProperty -LiteralPath $registration
    if ($entry.DisplayVersion -ne $version -or $entry.InstallLocation -ne $app -or
        $entry.UninstallString -ne ('"{0}\Uninstall.exe"' -f $app)) { throw 'Wrong Installed apps entry.' }
    foreach ($path in $start, $desktop) {
        if ($shell.CreateShortcut($path).TargetPath -ne $exe) { throw "Wrong shortcut at $path." }
    }
    Assert-Absent @("$root\Incoming", "$root\Previous")
}
function Assert-Payload {
    $files = @(Get-ChildItem -LiteralPath $Reference -File -Recurse -Force)
    $installed = @(Get-ChildItem -LiteralPath $app -File -Recurse -Force)
    if ($installed.Count -ne $files.Count + 2) { throw 'Unexpected installed file count.' }
    foreach ($source in $files) {
        $name = [IO.Path]::GetRelativePath($Reference, $source.FullName)
        $actual = (Get-FileHash -LiteralPath (Join-Path $app $name)).Hash
        if ($actual -ne (Get-FileHash -LiteralPath $source.FullName).Hash) { throw "Wrong payload at $name." }
    }
}
Assert-Absent @($root, $start, $desktop, $registration)
$createdProfile = !(Test-Path -LiteralPath $profileDir)
if ($CheckReopen -and !$Portable) { throw 'The restart test requires the desktop walkthrough.' }
if ($Portable -and (!$createdProfile -or $env:SPOKE_DESKTOP_TEST -ne '1')) {
    throw 'The launch test requires a clean desktop test runner.'
}
$shell = New-Object -ComObject WScript.Shell
$work = [IO.Directory]::CreateTempSubdirectory('spoke-setup-')
try {
    [void][IO.Directory]::CreateDirectory($profileDir)
    $sentinel = Join-Path $profileDir "$($work.Name).txt"
    Assert-Absent @($sentinel)
    [IO.File]::WriteAllText($sentinel, 'retained')
    $profileState = Get-ProfileState
    $unrelated = Join-Path $work.FullName 'unrelated'
    Invoke-Installer $Setup 0 "/S /D=$unrelated"
    Assert-Absent @($unrelated)
    Assert-Installed
    Assert-Payload
    # No process has an executable open. Only the instance guard can block these.
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    foreach ($name in 'Local\SpokeMail.Desktop', "Global\SpokeMail.Desktop.$sid") {
        $created = $false
        $instance = [Threading.Mutex]::new($false, $name, [ref] $created)
        try {
            if (!$created) { throw 'Spoke was already running before the update test.' }
            Invoke-Installer $Setup 2
            Invoke-Installer "$app\Uninstall.exe" 2 "/S _?=$app"
            Assert-Installed
        } finally { $instance.Dispose() }
    }
    Invoke-Installer $Setup
    Assert-Installed
    Assert-Payload

    if ($Portable) {
        # The first install preserved the sentinel. Give the app an empty start,
        # then check that repairs and uninstall preserve the profile it creates.
        [IO.File]::Delete($sentinel)
        [IO.Directory]::Delete($profileDir)
        $test = Join-Path $PSScriptRoot '..\..\test-desktop.ps1'
        $options = @()
        # Current source opts in even before its first release version bump.
        # The old public installers through 1.0.2 need a manual launch.
        if ($CheckReopen -or [version]$version -gt [version]'1.0.2') { $options += '-CheckReopen' }
        & "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -File $test -Archive $Portable -DirectSetup $Setup @options
        if ($LASTEXITCODE) { throw 'The installed or portable app failed its walkthrough.' }
        if (!(Test-Path -LiteralPath "$profileDir\mail" -PathType Container)) { throw 'Missing mail store.' }
        Assert-Absent @("$profileDir\sample")
        $createdProfile = $false
        [IO.File]::WriteAllText($sentinel, 'retained')
        $profileState = Get-ProfileState
        Assert-Payload
    }

    # A redirected TEMP must still allow an atomic repair on the profile drive.
    if ($env:RUNNER_TEMP -and [IO.Path]::GetPathRoot($env:RUNNER_TEMP) -ne [IO.Path]::GetPathRoot($root)) {
        Invoke-Installer $Setup -TempFolder $env:RUNNER_TEMP
        Assert-Installed
        Assert-Payload
    }
    # Simulate a halt after creating Incoming, before publishing the inventory.
    [void][IO.Directory]::CreateDirectory("$root\Incoming")
    # A file resembling an old staging orphan is not evidence of ownership.
    $unowned = Join-Path $root 'nstC0DE.tmp'
    Assert-Absent @($unowned)
    [IO.File]::WriteAllText($unowned, 'unrelated')
    Invoke-Installer $Setup
    Assert-Installed
    if ([IO.File]::ReadAllText($unowned) -cne 'unrelated') { throw 'Setup changed an unrelated temporary file.' }
    [IO.File]::Delete($unowned)
    Assert-Installed
    Assert-Payload
    $extra = Join-Path $app 'keep.txt'
    [IO.File]::WriteAllText($extra, 'unrelated')
    Invoke-Installer $Setup 2
    $uninstaller = Join-Path $work.FullName 'Remove.exe'
    Copy-Item -LiteralPath "$app\Uninstall.exe" -Destination $uninstaller
    Invoke-Installer $uninstaller 2 "/S _?=$app"
    if ([IO.File]::ReadAllText($extra) -cne 'unrelated') { throw 'Extra file changed.' }
    Assert-Installed
    [IO.File]::Delete($extra)
    Assert-Payload
    $locked = [IO.File]::Open($exe, 'Open', 'Read', 'None')
    try { Invoke-Installer $Setup 2 } finally { $locked.Dispose() }
    Assert-Installed
    # Use adjacent patch versions too. A major-version comparison alone
    # would let an older private installer replace a newer build.
    $release = [version]$version
    $newer = @('2.0.0')
    if ($release.Build -lt 65535) {
        $newer += "$($release.Major).$($release.Minor).$($release.Build + 1)"
    }
    foreach ($installedVersion in $newer) {
        Set-ItemProperty -LiteralPath $registration -Name DisplayVersion -Value $installedVersion
        Invoke-Installer $Setup 2
        if ((Get-ItemProperty -LiteralPath $registration).DisplayVersion -ne $installedVersion) {
            throw 'Downgrade accepted.'
        }
        Assert-Profile
    }
    if ($release.Build -gt 0) {
        $older = "$($release.Major).$($release.Minor).$($release.Build - 1)"
        Set-ItemProperty -LiteralPath $registration -Name DisplayVersion -Value $older
        # The previous version managed a resource that the new one no longer ships.
        $obsolete = 'obsolete-' + [guid]::NewGuid().ToString('N') + '.txt'
        [IO.File]::WriteAllText("$app\$obsolete", 'old version')
        [IO.File]::AppendAllText("$app\payload.ini", "$obsolete=1`r`n", [Text.Encoding]::ASCII)
        Invoke-Installer $Setup
        Assert-Installed
        Assert-Absent @("$app\$obsolete")
        Assert-Payload
    }

    # An interrupted update may leave the original payload in Previous.
    Set-ItemProperty -LiteralPath $registration -Name DisplayVersion -Value '0.9.0'
    [IO.Directory]::Move($app, "$root\Previous")
    [void][IO.Directory]::CreateDirectory($app)
    [void][IO.Directory]::CreateDirectory("$root\Incoming")
    Invoke-Installer $Setup
    Assert-Installed
    # A marked, partial extraction and a stale previous version should both be recoverable.
    foreach ($slot in 'Previous', 'Incoming') {
        [void][IO.Directory]::CreateDirectory("$root\$slot")
        Copy-Item -LiteralPath "$app\payload.ini" -Destination "$root\$slot"
        Copy-Item -LiteralPath $exe -Destination "$root\$slot"
    }
    [IO.File]::Delete($exe)
    Invoke-Installer $Setup
    Assert-Installed

    $link = $shell.CreateShortcut($desktop)
    $link.TargetPath = "$env:WINDIR\System32\notepad.exe"
    $link.Save()
    Invoke-Installer $Setup 2
    $quiet = (Get-ItemProperty -LiteralPath $registration).QuietUninstallString
    if ($quiet -ne ('"{0}\Uninstall.exe" /S' -f $app)) { throw 'Wrong silent uninstall command.' }
    # NSIS relaunches a temporary copy. Wait for it to remove the registry entry.
    Invoke-Installer "$app\Uninstall.exe"
    $deadline = [DateTime]::UtcNow.AddSeconds(90)
    while ((Test-Path -LiteralPath $registration) -and [DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 250
    }
    Assert-Absent @($root, $start, $registration)
    if ($shell.CreateShortcut($desktop).TargetPath -ne $link.TargetPath) { throw 'Replacement shortcut changed.' }
    Assert-Profile
    [IO.File]::Delete($desktop)
    [IO.File]::Delete($sentinel)
    if ($createdProfile) { [IO.Directory]::Delete($profileDir) }
    Write-Output 'Install, lock protection, patch upgrade, downgrade refusal, recovery, repair and uninstall passed.'
} finally { $work.Delete($true) }
