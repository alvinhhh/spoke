#Requires -Version 5.1
#Requires -PSEdition Desktop
# Starts the packaged app on a fresh GitHub-hosted Windows x64 runner. It must offer only real mailboxes and end at once
# when given the --sample switch of earlier versions. The test program from build.ps1 -SampleApp then opens the fictional
# inbox, reads one conversation and tests sidebars, reply, archive, undo, draft reopening and follow-ups. It delivers nothing.
# With -DirectSetup, check the registered portable and installed apps instead of starting SpokeSample.
# The app has one fixed storage folder per Windows user, so this never runs where that folder exists. Keep this file ASCII.
[CmdletBinding()]
param(
    [string] $Archive,
    # Test the installed shortcuts and portable ZIP with fictional provider registrations.
    [string] $DirectSetup,
    # Only for Setup built from current source. Older public installers have no restart option.
    [switch] $CheckReopen,
    # Leave the synthetic profile beside the normal path for a second clean first run.
    [switch] $KeepFixture,
    # The folder of SpokeSample.exe, the same app built to open fictional mail only.
    [string] $SampleApp,
    # A folder to create for pictures of the Spoke window. Without it none are taken.
    [string] $ScreenshotFolder,
    # For each start of the app. The first one on a new runner is slow.
    [ValidateRange(10, 300)] [int] $StartSeconds = 90,
    # For each later step.
    [ValidateRange(5, 120)] [int] $StepSeconds = 30
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# ---- Refuse anything but a disposable runner

if ($env:OS -ne 'Windows_NT' -or -not [Environment]::Is64BitProcess -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
    throw 'This test needs 64-bit Windows PowerShell 5.1 on Windows x64.'
}
if ($env:SPOKE_DESKTOP_TEST -ne '1' -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'This test runs only on a GitHub-hosted runner with SPOKE_DESKTOP_TEST=1. It opens the app with the storage of the current Windows user.'
}
if (-not $env:RUNNER_TEMP -or -not (Test-Path -LiteralPath $env:RUNNER_TEMP -PathType Container)) { throw 'RUNNER_TEMP is not a folder.' }
if (-not [Environment]::UserInteractive) { throw 'This test needs an interactive desktop.' }
if (Get-Process -Name SpokeMail, SpokeSample, SpokeBenchmark, spoke-handoff -ErrorAction SilentlyContinue) { throw 'Spoke is already running.' }
$storage = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'SpokeMail'
if (Test-Path -LiteralPath $storage) { throw 'Spoke already has storage for this Windows user. Use a fresh runner.' }
# Under powershell.exe -File, the script directory can be empty during parameter binding.
if (-not $PSBoundParameters.ContainsKey('Archive')) {
    if ($DirectSetup) { throw 'The installed app test requires the matching portable ZIP.' }
    $Archive = Join-Path $PSScriptRoot 'Desktop/bin/package/Spoke-win-x64-development.zip'
}
if (-not (Test-Path -LiteralPath $Archive -PathType Leaf)) { throw 'The app package is missing. Run build.ps1 first.' }
$Archive = (Resolve-Path -LiteralPath $Archive).ProviderPath
$Direct = [bool]$DirectSetup
if ($CheckReopen -and !$Direct) { throw 'The restart test requires a direct installer.' }
if ($Direct) {
    $installed = Join-Path $env:LOCALAPPDATA 'Programs\Spoke\App\SpokeMail.exe'
    $startLink = Join-Path ([Environment]::GetFolderPath('Programs')) 'Spoke.lnk'
    $desktopLink = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Spoke.lnk'
    $shell = New-Object -ComObject WScript.Shell
    foreach ($path in $startLink, $desktopLink) {
        $entry = $shell.CreateShortcut($path)
        if ($entry.TargetPath -ne $installed -or $entry.Arguments) { throw 'Unexpected Spoke shortcut.' }
    }
} else {
    if (-not $PSBoundParameters.ContainsKey('SampleApp')) {
        $SampleApp = Join-Path $PSScriptRoot 'Desktop/bin/package/sample'
    }
    if (-not (Test-Path -LiteralPath (Join-Path $SampleApp 'SpokeSample.exe') -PathType Leaf)) {
        throw 'The sample test program is missing. Run build.ps1 -SampleApp first.'
    }
    $SampleApp = (Resolve-Path -LiteralPath $SampleApp).ProviderPath
}
if ($ScreenshotFolder) {
    $ScreenshotFolder = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ScreenshotFolder)
    if (Test-Path -LiteralPath $ScreenshotFolder) { throw 'The screenshot folder already exists.' }
}

Add-Type -AssemblyName System.IO.Compression.FileSystem, System.Windows.Forms, UIAutomationClient, UIAutomationTypes
Add-Type -LiteralPath (Join-Path $PSScriptRoot 'TestDesktop.cs') -ReferencedAssemblies System.Drawing

# ---- Steps

$button = [SpokeTestWindow]::Button
$link = [SpokeTestWindow]::Hyperlink
$text = [SpokeTestWindow]::Text
$edit = [SpokeTestWindow]::Edit
$row = [SpokeTestWindow]::ListItem
$list = [SpokeTestWindow]::List
$subject = 'Revised quote for the print run'
$schedule = 'Schedule sending' + [char]0x2026
# The list adds the number of messages. The mailbox tells the work account from the personal one.
$quote = [string[]] ("$subject (2)", 'Mailbox alex@northwind.example')
$queuedQuote = [string[]] ($quote + 'Reply in Outbox')
$weekend = [string[]] ('Saturday at the ceramics studio', 'Mailbox alex@harbor.example')
$script:app = $null
$script:ui = $null

function Wait-Until([string] $What, [int] $Seconds, [scriptblock] $Test) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($script:app.HasExited) { throw "Spoke exited with code $($script:app.ExitCode) while the test waited for $What." }
        if (& $Test) { return }
        Start-Sleep -Milliseconds 250
    } while ($clock.Elapsed.TotalSeconds -lt $Seconds)
    $reason = ''
    if ($script:ui) {
        if ($script:ui.Problem) { $reason = ' ' + $script:ui.Problem }
        if ($script:ui.Exists($text, "Couldn$([char]0x2019)t open mail on this device")) { $reason = ' Spoke could not open its local mail store.' }
    }
    if ($script:ui -and $What -like '*personal sample message*') {
        $loaded = -not $script:ui.RowAbsent($weekend)
        $combined = (Test-CombinedScope)
        $editing = $script:ui.Shows($button, 'Close search')
        $selected = $script:ui.RowSelected($quote)
        $reason += " Personal row present=$loaded, combined scope=$combined, search=$editing, work row selected=$selected."
    }
    throw "Timed out after $Seconds seconds waiting for $What.$reason"
}

function Save-Screenshot([string] $Name) {
    if (-not $ScreenshotFolder -or -not $script:ui) { return }
    # UI Automation can see a new page before its first frame is on screen.
    $previous = switch ($Name) {
        'server-email' { Join-Path $ScreenshotFolder 'first-connect.png' }
        'server-review' { Join-Path $ScreenshotFolder 'server-email.png' }
        'server-settings' { Join-Path $ScreenshotFolder 'server-review.png' }
        'server-port-error' { Join-Path $ScreenshotFolder 'server-settings.png' }
        'original'      { Join-Path $ScreenshotFolder 'reply.png' }
        'contact-history' { Join-Path $ScreenshotFolder 'inbox.png' }
        'conversation'  { Join-Path $ScreenshotFolder 'reply.png' }
        'preview'       { Join-Path $ScreenshotFolder 'quote.png' }
        'reply'         { Join-Path $ScreenshotFolder 'quote.png' }
        'reopened-draft' { Join-Path $ScreenshotFolder 'archived-quote.png' }
        'follow-ups'    { Join-Path $ScreenshotFolder 'reopened-draft.png' }
        'earlier-match' { Join-Path $ScreenshotFolder 'matched-price.png' }
        'link-review'   { Join-Path $ScreenshotFolder 'layout-message.png' }
        'wide-inbox'    { Join-Path $ScreenshotFolder 'split.png' }
        'matched-price' { Join-Path $ScreenshotFolder 'wide-inbox.png' }
        default         { '' }
    }
    $tries = if ($previous) { 12 } else { 3 }
    for ($attempt = 1; $attempt -le $tries; $attempt++) {
        try {
            [void][IO.Directory]::CreateDirectory($ScreenshotFolder)
            $script:ui.Save((Join-Path $ScreenshotFolder "$Name.png"), $previous)
            return
        } catch {
            if ($attempt -lt $tries) { Start-Sleep -Milliseconds 250; continue }
            if ($Name -in 'first-connect','server-email','server-review','server-settings','server-port-error',
                'inbox','contact-history','quote','preview','reply','split','layout-message','link-review','wide-inbox','matched-price','earlier-match','archived-quote','reopened-draft',
                'follow-ups','follow-up-done','follow-up-undone') { throw }
            Write-Warning "No screenshot of $Name. $($_.Exception.Message)"
        }
    }
}

# Neither a shortcut nor Setup gives us the new app's process handle.
# Only adopt the newly started copy in the verified installation directory.
function Get-InstalledSpoke {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        $candidates = @(Get-Process -Name SpokeMail -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $installed })
        if ($candidates.Count -gt 1) { throw 'More than one installed copy of Spoke started.' }
        if ($candidates.Count -eq 1) {
            # Keep the handle so Windows PowerShell can read ExitCode after close.
            $null = $candidates[0].Handle
            return $candidates[0]
        }
        Start-Sleep -Milliseconds 200
    } while ($clock.Elapsed.TotalSeconds -lt $StartSeconds)
    throw 'The installed Spoke executable did not start.'
}

# The packaged app has no fictional mail and no way to it. -Sample starts the test program built for it instead.
function Start-Spoke([switch] $Sample, [string] $Arguments, [string] $Shortcut) {
    $program = if ($Sample) { Join-Path $SampleApp 'SpokeSample.exe' } else { Join-Path $work 'SpokeMail.exe' }
    if ($Shortcut) { $program = $Shortcut }
    $start = New-Object Diagnostics.ProcessStartInfo $program, $Arguments
    $start.WorkingDirectory = Split-Path -Parent $program
    $start.UseShellExecute = [bool]$Shortcut
    $script:ui = $null
    if ($Shortcut -and (Get-Process -Name SpokeMail -ErrorAction SilentlyContinue)) {
        throw 'Spoke is still running before shortcut activation.'
    }
    $launched = [Diagnostics.Process]::Start($start)
    if ($Shortcut) { $launched = Get-InstalledSpoke }
    $script:app = $launched
    if ($Arguments) { return }
    Connect-SpokeWindow
}

function Connect-SpokeWindow([IntPtr] $Previous = [IntPtr]::Zero) {
    Wait-Until 'the Spoke window' $StartSeconds {
        $script:app.Refresh()
        $script:app.MainWindowHandle -ne $Previous -and [SpokeTestWindow]::IsAppWindow($script:app.MainWindowHandle)
    }
    $script:ui = New-Object SpokeTestWindow $script:app.MainWindowHandle, $script:app.Id
}

function Test-FirstUse([string] $Decision) {
    Wait-Until 'Microsoft component terms before mail opens' $StartSeconds {
        $script:ui.Shows($text, 'Microsoft component terms') -and
        $script:ui.Shows($edit, 'Windows SDK, Windows App SDK and .NET Library License') -and
        $script:ui.Shows($button, 'Accept') -and !$script:ui.Disabled('Accept') -and
        $script:ui.Shows($button, 'Decline and exit') -and
        $script:ui.Absent($edit, 'Email address')
    }
    if (Test-Path -LiteralPath $storage) { throw 'Spoke opened storage before a decision.' }
    $review = $script:app.MainWindowHandle
    if (!$script:ui.Press($Decision)) { throw 'Could not invoke the terms decision.' }
    $script:ui = $null
    if ($Decision -eq 'Decline and exit') {
        if (!$script:app.WaitForExit($StepSeconds * 1000) -or $script:app.ExitCode -ne 0) { throw 'Decline did not exit cleanly.' }
        if (Test-Path -LiteralPath $storage) { throw 'Decline wrote a receipt or opened the mail store.' }
        return
    }
    Connect-SpokeWindow $review
    if (!(Test-Path -LiteralPath (Join-Path $storage 'microsoft-terms.sha256') -PathType Leaf)) { throw 'Missing terms receipt.' }
}

function Stop-Spoke {
    $script:app.Refresh()
    if (-not $script:app.CloseMainWindow()) { throw 'Spoke has no window to close.' }
    if (-not $script:app.WaitForExit($StepSeconds * 1000)) { throw "Spoke did not close within $StepSeconds seconds." }
    if ($script:app.ExitCode -ne 0) { throw "Spoke closed with exit code $($script:app.ExitCode)." }
    $script:ui = $null
}

function Test-SetupWhileOpen {
    $setup = Start-Process -FilePath $DirectSetup -ArgumentList '/S' -PassThru
    $null = $setup.Handle
    if (-not $setup.WaitForExit(60000) -or $setup.ExitCode -ne 2) {
        throw 'Setup did not refuse to replace a running copy of Spoke.'
    }
    Wait-Until 'the same window after refusing an update' $StepSeconds {
        $script:ui.Shows($text, 'Spoke') -and $script:ui.PreviewHolds('Email address', 'other@web.de')
    }
}

function Assert-InstalledSignIn {
    Wait-Until 'the installed sign-in page' $StartSeconds {
        $script:ui.FocusedEdit('Email address', '') -and
        $script:ui.Shows($text, 'Gmail, Outlook, iCloud, IMAP or POP3') -and
        $script:ui.Absent($button, 'Try sample inbox')
    }
}

function Test-SetupReopen {
    if (Get-Process -Name SpokeMail -ErrorAction SilentlyContinue) { throw 'Spoke was running before the restart test.' }
    $receipt = Join-Path $storage 'microsoft-terms.sha256'
    $before = (Get-FileHash -LiteralPath $receipt).Hash
    $marker = Join-Path $storage ('mail\restart-' + [guid]::NewGuid().ToString('N') + '.txt')
    [IO.File]::WriteAllText($marker, 'cached')

    # Match the shell activation used by Restart to update. Setup must exit on
    # its own and release both instance locks before it launches the app.
    $start = New-Object Diagnostics.ProcessStartInfo $DirectSetup, '/REOPEN'
    $start.UseShellExecute = $true
    $start.WorkingDirectory = Split-Path -Parent $DirectSetup
    $setup = [Diagnostics.Process]::Start($start)
    $null = $setup.Handle
    if (-not $setup.WaitForExit(150000) -or $setup.ExitCode -ne 0) { throw 'Setup failed to finish the update.' }
    $script:app = Get-InstalledSpoke
    Connect-SpokeWindow
    Assert-InstalledSignIn
    Stop-Spoke
    if ((Get-FileHash -LiteralPath $receipt).Hash -cne $before -or [IO.File]::ReadAllText($marker) -cne 'cached') {
        throw 'Restart changed the terms receipt or cleared the mail folder.'
    }
    [IO.File]::Delete($marker)
    Write-Output 'Passed: Setup /REOPEN restarted the installed app with the existing profile.'
}

function Test-CombinedScope {
    if ($script:ui.Shows($button, 'All accounts') -and $script:ui.Shows($text, 'Sample mail')) { return $true }
    return $script:ui.Shows($text, ('All accounts ' + [char]0xB7 + ' Sample mail'))
}

function Assert-SampleInbox([int] $Seconds) {
    Wait-Until 'the work quote in the sample inbox' $Seconds { $script:ui.ShowsParts($row, $quote) }
    Wait-Until 'the personal sample message' $StepSeconds { $script:ui.ShowsParts($row, $weekend) }
    Wait-Until 'no sign-in page in the test program' $StepSeconds { $script:ui.Absent($edit, 'Email address') }
}

function Send-SpokeKeys([string] $Keys, [switch] $InPalette, [string[]] $OnRow,
                        [string[]] $FocusOnly, [string[]] $KeepDraft) {
    if ($InPalette) {
        # WinUI can report focus on the host pane as well as the edit inside it.
        $window = [System.Windows.Automation.AutomationElement]::FromHandle($script:app.MainWindowHandle)
        $filter = [System.Windows.Automation.AndCondition]::new(
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, 'Find a command'),
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::HasKeyboardFocusProperty, $true))
    }
    Wait-Until "Spoke to receive $Keys" $StepSeconds {
        if ($OnRow -and -not ($script:ui.RowSelected($OnRow) -and $script:ui.FocusedQuote($false, $OnRow))) { return $false }
        if ($FocusOnly -and -not $script:ui.FocusedQuote($false, $FocusOnly)) { return $false }
        if ($KeepDraft -and -not $script:ui.DraftRows($KeepDraft, $OnRow, 1)) { return $false }
        try {
            $focus = [System.Windows.Automation.AutomationElement]::FocusedElement
            if (-not $focus -or $focus.Current.ProcessId -ne $script:app.Id) { return $false }
            if ($InPalette -and -not $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $filter)) { return $false }
        } catch [System.Windows.Automation.ElementNotAvailableException] { return $false }
        if ([System.Windows.Forms.Control]::ModifierKeys -ne [System.Windows.Forms.Keys]::None) { return $false }
        [System.Windows.Forms.SendKeys]::SendWait($Keys)
        return $true
    }
}

function Assert-ContactHistory([switch] $Personal) {
    # Both inbox rows are from Maya. Match the history buttons by subject,
    # independent of the unread prefix, localized date and inbox row text.
    $expected = 'Press proof timing', 'Red ink swatches'
    $other = 'Birthday cake', 'Movie on the lawn'
    if ($Personal) { $expected, $other = $other, $expected }
    $history = if ($Personal) { 'Recent in Personal' } else { 'Recent in Work' }
    Wait-Until "Maya's history with $($expected[0])" $StepSeconds {
        if (-not $script:ui.Shows($text, $history) -or
            -not $script:ui.Shows($button, 'Hide context sidebar') -or
            -not $script:ui.Absent($button, 'Show context sidebar') -or
            -not $script:ui.Shows($button, 'Compose to maya@paper.example')) { return $false }
        foreach ($title in $expected) {
            if (-not $script:ui.ShowsParts($button, $title)) { return $false }
        }
        foreach ($title in $other) {
            if ($script:ui.ShowsParts($button, $title)) { throw "Maya's history includes $title from the other mailbox." }
            if ($script:ui.Problem) { return $false }
        }
        return $true
    }
}

# The conversation can finish rendering before its contact. A narrow window
# with a collapsed sidebar has no contact to wait for.
function Assert-VisibleContact([string] $Address) {
    Wait-Until "the contact for $Address or a collapsed sidebar" $StepSeconds {
        $script:ui.Shows($button, 'Show context sidebar') -or
            $script:ui.Shows($button, "Compose to $Address")
    }
}

function Hide-InboxMailboxes {
    Send-SpokeKeys '^b' -OnRow $quote
    Wait-Until 'Ctrl+B to hide mailboxes' $StepSeconds {
        $script:ui.Shows($button, 'Show mailbox sidebar') -and $script:ui.Shows($button, 'New message')
    }
}

function Switch-InboxMailbox([string] $Current, [string] $Target) {
    Wait-Until "the $Current mailbox switcher" $StepSeconds { $script:ui.Press($Current) }
    # A WinUI radio menu item exposes a toggle or selection pattern depending on the runtime.
    Wait-Until "the mailbox choice $Target" $StepSeconds {
        $window = [System.Windows.Automation.AutomationElement]::FromHandle($script:app.MainWindowHandle)
        $filter = [System.Windows.Automation.AndCondition]::new(
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::MenuItem),
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $Target))
        try {
            $item = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $filter)
            if (-not $item -or $item.Current.IsOffscreen -or -not $item.Current.IsEnabled -or $item.Current.ProcessId -ne $script:app.Id) { return $false }
            $operation = $null
            if ($item.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref] $operation)) { $operation.Invoke() }
            elseif ($item.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref] $operation)) { $operation.Toggle() }
            else {
                $item.SetFocus()
                if (-not $item.Current.HasKeyboardFocus) { return $false }
                [System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
            }
            return $true
        } catch [System.Windows.Automation.ElementNotAvailableException] { return $false }
    }
}

function Assert-InboxHover([switch] $Dismissed) {
    # Unlike Maya, Sam appears in only one mailbox. The row name always includes
    # the address, so check the visible account label inside the row separately.
    $scope = [System.Windows.Automation.TreeScope]::Descendants
    $items = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::ListItem)
    $pointer = @{ moves = 0; found = $false; labels = 0; tools = 0 }
    $what = if ($Dismissed) { 'J to dismiss the hover tools and keep the mailbox visible' } else { 'the mailbox and hover tools on the unselected layout row' }
    try { Wait-Until $what $StepSeconds {
        try {
            $handle = $script:app.MainWindowHandle
            $window = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
            if ($window.Current.ProcessId -ne $script:app.Id) { return $false }
            foreach ($item in $window.FindAll($scope, $items)) {
                $info = $item.Current
                if ($info.IsOffscreen -or -not $info.IsEnabled -or $info.ProcessId -ne $script:app.Id -or
                    $info.Name -notlike '*Sam Rivera, Page layouts for review*' -or
                    $info.Name -notmatch ', Mailbox alex@(northwind|harbor)\.example(,|$)') { continue }
                $pointer.found = $true
                $mailbox = if ($Matches[1] -eq 'northwind') { 'Work' } else { 'Personal' }
                $selection = $item.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
                if ($selection.Current.IsSelected) { throw 'Hover selected the layout proof.' }
                $bounds = $info.BoundingRectangle
                if ($bounds.Width -le 0 -or $bounds.Height -le 0) { return $false }

                $labels = @()
                $tools = @()
                foreach ($child in $item.FindAll($scope, [System.Windows.Automation.Condition]::TrueCondition)) {
                    $part = $child.Current
                    $rect = $part.BoundingRectangle
                    if ($part.IsOffscreen -or $rect.Width -le 0 -or $rect.Height -le 0) { continue }
                    if ($part.ControlType -eq [System.Windows.Automation.ControlType]::Text -and $part.Name -in 'Work','Personal') {
                        $labels += $part.Name
                    }
                    if ($part.ControlType -in [System.Windows.Automation.ControlType]::Button,[System.Windows.Automation.ControlType]::CheckBox) {
                        $tools += $part.Name
                    }
                }
                $pointer.labels = $labels.Count
                $pointer.tools = $tools.Count
                if ($Dismissed) {
                    $select = [System.Windows.Automation.PropertyCondition]::new(
                        [System.Windows.Automation.AutomationElement]::NameProperty, 'Select conversation')
                    return $tools.Count -eq 1 -and $tools[0] -eq 'Done' -and $labels.Count -eq 1 -and
                        $labels[0] -eq $mailbox -and -not $window.FindFirst($scope, $select)
                }
                if (-not ($script:ui.RowSelected($quote) -and $script:ui.FocusedQuote($false, $quote))) { return $false }
                # Done stays visible without hover. Narrow rows omit Star and Trash.
                if ($pointer.moves -gt 0 -and $labels.Count -eq 1 -and $labels[0] -eq $mailbox -and
                    $tools -contains 'Select conversation' -and $tools -contains 'Done' -and
                    ($tools -contains 'Mark as read' -or $tools -contains 'Mark as unread')) { return $true }

                # Scrolling to the selection can clear a first hover. Stay inside this row while the list settles.
                if ([System.Windows.Forms.Control]::MouseButtons -ne [System.Windows.Forms.MouseButtons]::None) { return $false }
                $x = $bounds.Left + $bounds.Width / (2 + ($pointer.moves % 2))
                if ($script:ui.Hover($x, ($bounds.Top + $bounds.Height / 2))) { $pointer.moves++ }
                return $false
            }
            return $false
        } catch [System.Windows.Automation.ElementNotAvailableException] { return $false }
    } } catch {
        throw "$($_.Exception.Message) Row present=$($pointer.found), moves=$($pointer.moves), mailbox labels=$($pointer.labels), tools=$($pointer.tools)."
    }
}

function Test-InboxSidebars {
    Wait-Until 'the mailbox sidebar beside the inbox' $StepSeconds {
        $script:ui.Shows($button, 'Hide mailbox sidebar') -and $script:ui.Absent($button, 'Show mailbox sidebar') -and
            $script:ui.Shows($button, 'All accounts') -and $script:ui.Exists($button, 'More') -and
            $script:ui.Exists($button, 'All mail')
    }
    # At the minimum width for the reading-pane test the right pane can
    # fold automatically. Hiding the left pane makes room for it there.
    $folded = $script:ui.Shows($button, 'Show context sidebar')
    if (-not $folded) { Assert-ContactHistory }
    Save-Screenshot 'inbox'

    if ($folded) {
        Write-Output 'The maximized window fits one sidebar. Checking contact history with mailboxes hidden.'
        Hide-InboxMailboxes
        Assert-ContactHistory
    }
    Wait-Until 'the previous work conversation in the context sidebar' $StepSeconds {
        $script:ui.PressHistory('Press proof timing')
    }
    Wait-Until 'the earlier work message, with its body' $StepSeconds {
        $script:ui.Shows($text, 'Mailbox Work') -and
        $script:ui.AreaHolds('Conversation, newest message first', [string[]] ('both proofs together on Tuesday')) -and
            $script:ui.Shows($button, 'Close conversation') -and $script:ui.Shows($button, 'Open conversation')
    }
    Save-Screenshot 'contact-history'
    # The window caption also exposes a Close button through UI Automation.
    Wait-Until 'the conversation close button' $StepSeconds { $script:ui.Press('Close conversation') }
    Wait-Until 'the original inbox selection after the preview' $StepSeconds {
        $script:ui.Absent($button, 'Close conversation') -and $script:ui.RowSelected($quote)
    }
    Assert-ContactHistory
    Send-SpokeKeys '^.' -OnRow $quote
    Wait-Until 'Ctrl+period to hide contact details' $StepSeconds {
        $script:ui.Shows($button, 'Show context sidebar') -and $script:ui.Absent($button, 'Compose to maya@paper.example')
    }
    Send-SpokeKeys '^.' -OnRow $quote
    Assert-ContactHistory

    Assert-InboxHover
    Send-SpokeKeys 'j' -OnRow $quote
    Wait-Until 'J to select and focus the personal message' $StepSeconds {
        $script:ui.RowSelected($weekend) -and $script:ui.FocusedQuote($false, $weekend)
    }
    Assert-InboxHover -Dismissed
    Write-Output 'Passed: hovering the layout proof showed its mailbox and tools without moving selection. J dismissed them.'
    Assert-ContactHistory -Personal
    Send-SpokeKeys 'k' -OnRow $weekend
    Assert-ContactHistory
    if (-not $folded) { Hide-InboxMailboxes }
    Send-SpokeKeys '^b' -OnRow $quote
    Wait-Until 'Ctrl+B to restore the mailbox sidebar' $StepSeconds {
        $script:ui.Absent($button, 'Show mailbox sidebar') -and $script:ui.Shows($button, 'Hide mailbox sidebar')
    }

    Switch-InboxMailbox 'All accounts' 'alex@harbor.example'
    Wait-Until 'the personal inbox without the work quote' $StepSeconds {
        $script:ui.RowAbsent($quote) -and $script:ui.RowSelected($weekend) -and $script:ui.FocusedQuote($false, $weekend)
    }
    if (-not $folded) { Assert-ContactHistory -Personal }
    Switch-InboxMailbox 'alex@harbor.example' 'All accounts'
    Assert-SampleInbox $StepSeconds
    Wait-Until 'the unified inbox with the work quote selected and focused' $StepSeconds {
        (Test-CombinedScope) -and
            $script:ui.RowSelected($quote) -and $script:ui.FocusedQuote($false, $quote)
    }
    if (-not $folded) { Assert-ContactHistory }
}

function Select-LoadedConversations([string[]] $Cursor) {
    Send-SpokeKeys '^k' -OnRow $Cursor
    Send-SpokeKeys 'select all' -InPalette
    Wait-Until 'the command for loaded conversations' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Select all loaded conversations', 'Ctrl+A'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'both mailboxes selected with focus on the original row' $StepSeconds {
        $script:ui.RowSelected($quote) -and $script:ui.RowSelected($weekend) -and
            $script:ui.FocusedQuote($false, $Cursor)
    }
}

function Test-LoadedSelection {
    Select-LoadedConversations $quote
    Send-SpokeKeys '^+a' -OnRow $quote
    Wait-Until 'Ctrl+Shift+A to leave focus without an actionable selection' $StepSeconds {
        $script:ui.FocusedQuote($false, $quote) -and $script:ui.ShowsParts($row, $weekend) -and
            -not $script:ui.RowSelected($quote) -and -not $script:ui.RowSelected($weekend)
    }
    Send-SpokeKeys 'x' -FocusOnly $quote
    Wait-Until 'X to select only the focused conversation' $StepSeconds {
        $script:ui.RowSelected($quote) -and -not $script:ui.RowSelected($weekend)
    }

    # A fallback to the first row would also pass the first case.
    Send-SpokeKeys 'j' -OnRow $quote
    Select-LoadedConversations $weekend
    Send-SpokeKeys '^k' -OnRow $weekend
    Send-SpokeKeys 'clear selection' -InPalette
    Wait-Until 'Clear selection in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Clear selection', 'Ctrl+Shift+A'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'the empty selection with focus on the second row' $StepSeconds {
        $script:ui.FocusedQuote($false, $weekend) -and $script:ui.ShowsParts($row, $quote) -and
            -not $script:ui.RowSelected($quote) -and -not $script:ui.RowSelected($weekend)
    }
    Send-SpokeKeys 'x' -FocusOnly $weekend
    Wait-Until 'X to select only the second row' $StepSeconds {
        $script:ui.RowSelected($weekend) -and -not $script:ui.RowSelected($quote)
    }
    Send-SpokeKeys 'k' -OnRow $weekend
    Wait-Until 'the work conversation to regain focus' $StepSeconds {
        $script:ui.RowSelected($quote) -and $script:ui.FocusedQuote($false, $quote) -and
            -not $script:ui.RowSelected($weekend)
    }
}

function Test-DoneShortcut([bool] $Visible) {
    try {
        $window = [System.Windows.Automation.AutomationElement]::FromHandle($script:app.MainWindowHandle)
        if ($window.Current.ProcessId -ne $script:app.Id) { return $false }
        $id = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::AutomationIdProperty, 'ArchiveShortcut')
        $hint = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $id)
        $shown = $hint -and -not $hint.Current.IsOffscreen -and $hint.Current.Name -eq 'Done'
        return [bool]$shown -eq $Visible
    } catch [System.Windows.Automation.ElementNotAvailableException] { return $false }
}

function Test-DismissFilters([string[]] $ExpectedRow) {
    Send-SpokeKeys '^k' -OnRow $ExpectedRow
    Send-SpokeKeys 'search filters' -InPalette
    Wait-Until 'Search filters in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Search filters'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'Cancel in Search filters' $StepSeconds {
        $script:ui.Shows($edit, 'From') -and $script:ui.Press('Cancel')
    }
    Wait-Until 'the selected message after dismissing filters' $StepSeconds {
        $script:ui.Absent($button, 'Close search') -and $script:ui.RowSelected($ExpectedRow) -and
            $script:ui.FocusedQuote($false, $ExpectedRow)
    }
}

function Test-SearchAndReturn {
    Test-DismissFilters $quote
    # Returning to the first row unconditionally would also pass the first check.
    Send-SpokeKeys 'j' -OnRow $quote
    Test-DismissFilters $weekend
    Send-SpokeKeys '^k' -OnRow $weekend
    Send-SpokeKeys '{ESC}' -InPalette
    Send-SpokeKeys 'k' -OnRow $weekend
    Wait-Until 'K to move back to the work message after closing Commands' $StepSeconds {
        $script:ui.RowSelected($quote) -and $script:ui.FocusedQuote($false, $quote)
    }

    Wait-Until 'the Search button' $StepSeconds { $script:ui.Press('Search') }
    Wait-Until 'keyboard focus in the empty search field' $StepSeconds { $script:ui.SearchQuote($false, $false) }
    Wait-Until 'local results while typing' $StepSeconds {
        $script:ui.ShowsParts($row, $quote) -and $script:ui.RowAbsent($weekend)
    }
    Wait-Until 'search-specific shortcuts' $StepSeconds {
        $script:ui.Shows($text, 'Results') -and $script:ui.Shows($text, 'Close search') -and
            (Test-DoneShortcut $false)
    }
    Save-Screenshot 'search'
    Wait-Until 'Enter in the search field' $StepSeconds { $script:ui.SearchQuote($true, $false) }
    Wait-Until 'the work result to receive Esc' $StepSeconds {
        $script:ui.RowSelected($quote) -and $script:ui.FocusedQuote($true, $quote)
    }
    Assert-SampleInbox $StepSeconds
    Wait-Until 'the inbox to regain focus' $StepSeconds {
        $script:ui.Absent($button, 'Close search') -and $script:ui.RowSelected($quote) -and
            $script:ui.FocusedQuote($false, $quote)
    }

    Wait-Until 'search to reopen' $StepSeconds { $script:ui.Press('Search') }
    Wait-Until 'Escape during a pending search' $StepSeconds { $script:ui.SearchQuote($false, $true) }
    Wait-Until 'the pending query to close' $StepSeconds {
        $script:ui.Absent($button, 'Close search') -and $script:ui.RowSelected($quote) -and
            $script:ui.FocusedQuote($false, $quote)
    }
    Assert-SampleInbox $StepSeconds
}

function Test-ReadingPane {
    # The initial window can be narrower than the two-pane layout.
    $divider = "List width. Use the left and right arrow keys."
    $script:ui.Maximize()
    Wait-Until 'room for two panes after expanding the window' $StepSeconds {
        $script:ui.Shows($button, 'Show reading pane')
    }
    Wait-Until 'focus on the Work row with the divider out of the keyboard order' $StepSeconds {
        $script:ui.Absent([SpokeTestWindow]::Thumb, $divider) -and $script:ui.FocusedQuote($false, $quote)
    }
    Wait-Until 'P on the restored Work row' $StepSeconds { $script:ui.TogglePane($quote) }
    Wait-Until 'the same selected row beside the corrected price' $StepSeconds {
        $script:ui.Shows([SpokeTestWindow]::Thumb, $divider) -and
            $script:ui.RowSelected($quote) -and $script:ui.FocusedQuote($false, $quote) -and
            $script:ui.ShowsParts($text, [string[]] ('Hi Alex,', 'The new quote is USD 650 for all 400 copies, including delivery.'))
    }
    Save-Screenshot 'split'
    Wait-Until 'P to return from the reading pane' $StepSeconds { $script:ui.TogglePane($quote) }
    Wait-Until 'the Work row to keep keyboard focus in the wide list' $StepSeconds {
        $script:ui.Absent([SpokeTestWindow]::Thumb, $divider) -and
            $script:ui.RowSelected($quote) -and $script:ui.FocusedQuote($false, $quote) -and
            $script:ui.Absent($text, 'Maya Patel <maya@paper.example>')
    }
}

function Test-LinkReview {
    $layouts = [string[]] ('Sam Rivera', 'Page layouts for review')
    Wait-Until 'the layout proof in the inbox' $StepSeconds { $script:ui.OpenRow($layouts) }
    Wait-Until 'the complete message with two destinations' $StepSeconds {
        $script:ui.Absent($list, 'Conversations') -and $script:ui.Shows($button, 'Review 2 links') -and
            $script:ui.ShowsParts($text, [string[]] ('Narrow margins', 'Wide margins'))
    }
    Save-Screenshot 'layout-message'
    $second = 'Review link 2 to press.example.com'
    Wait-Until 'the wide proof in the message body' $StepSeconds { $script:ui.ReviewLink($second) }
    Wait-Until 'only the selected proof and its exact actions' $StepSeconds {
        $script:ui.Shows($text, 'https://press.example.com/layouts/wide?proof=2#captions') -and
            $script:ui.Exists($button, 'Copy link 2 to press.example.com') -and
            $script:ui.Exists($button, 'Open link 2 to press.example.com') -and
            $script:ui.Absent($button, 'Copy link 1 to press.example.com') -and
            $script:ui.Absent($button, 'Open link 1 to press.example.com')
    }
    Wait-Until 'Cancel for the second link' $StepSeconds { $script:ui.Press('Cancel') }
    Wait-Until 'focus on the exact link in the message' $StepSeconds {
        $script:ui.Absent($button, 'Open link 2 to press.example.com') -and $script:ui.FocusedLink($second)
    }
    Wait-Until 'the address review button' $StepSeconds { $script:ui.Press('Review 2 links') }
    # Inspect the choices without using the clipboard or asking Windows to open a site.
    Wait-Until 'the literal proof addresses and explicit choices' $StepSeconds {
        $script:ui.Shows($text, 'Opening a link can tell the sender you visited it.') -and
            $script:ui.Exists($text, 'https://press.example.com/layouts/narrow') -and
            $script:ui.Exists($text, 'https://press.example.com/layouts/wide?proof=2#captions') -and
            $script:ui.Exists($button, 'Copy link 1 to press.example.com') -and
            $script:ui.Exists($button, 'Open link 2 to press.example.com')
    }
    Save-Screenshot 'link-review'
    Wait-Until 'Cancel in the link review' $StepSeconds { $script:ui.Press('Cancel') }
    Wait-Until 'the links to close on the original message' $StepSeconds {
        $script:ui.Absent($button, 'Open link 2 to press.example.com') -and
            $script:ui.FocusedButton('Review 2 links') -and $script:ui.Press('Back to the list')
    }
    Wait-Until 'keyboard focus on the layout proof in the inbox' $StepSeconds {
        $script:ui.RowSelected($layouts) -and $script:ui.FocusedQuote($false, $layouts)
    }
}

function Test-EarlierSearchResult {
    # The reading-pane test maximizes the window. Keep comparing real frames
    # at identical dimensions, including when the initial window was narrow.
    Save-Screenshot 'wide-inbox'
    Wait-Until 'the Search control after Undo' $StepSeconds { $script:ui.Press('Search') }
    Wait-Until 'the price of the earlier estimate in search' $StepSeconds {
        $script:ui.SearchQuote($false, $false, $true)
    }
    $result = [string[]] ($quote + 'Found in an earlier message' + 'USD 800' + 'Latest message: ' + 'USD 650')
    Wait-Until 'an earlier price identified in the Work result' $StepSeconds {
        $script:ui.ShowsParts($row, $result) -and $script:ui.RowAbsent($weekend)
    }
    Save-Screenshot 'matched-price'
    Wait-Until 'the search result to open' $StepSeconds { $script:ui.OpenRow($result) }
    Wait-Until 'the estimate expanded without a second click' $StepSeconds {
        $script:ui.Absent($list, 'Conversations') -and
            $script:ui.ShowsToolbarReply(('Reply to latest ' + [char]0xB7 + ' Work')) -and
            $script:ui.ShowsParts($text, [string[]] ('Hi Alex,', 'The first estimate for 400 copies of Field Notes is USD 800.'))
    }
    Assert-VisibleContact 'maya@paper.example'
    Save-Screenshot 'earlier-match'
    Wait-Until 'Go to latest beside the earlier match' $StepSeconds {
        $script:ui.Shows($text, 'Earlier match') -and $script:ui.Press('Go to latest')
    }
    Wait-Until 'Back to match beside the corrected price' $StepSeconds {
        $script:ui.ShowsToolbarReply(('Reply to latest ' + [char]0xB7 + ' Work')) -and
        $script:ui.Shows($text, 'Latest') -and $script:ui.ShowsParts($text, [string[]] ('Hi Alex,', 'The new quote is USD 650')) -and
            $script:ui.Press('Back to match')
    }
    Wait-Until 'Space to fold the focused match' $StepSeconds {
        $script:ui.EarlierKey('Maya Patel <maya@paper.example>', $true, 'Space')
    }
    Wait-Until 'Go to latest on the folded estimate' $StepSeconds {
        $script:ui.ReachEarlier($subject, 'USD 800') -and $script:ui.Press('Go to latest')
    }
    Wait-Until 'Back to match after folding the estimate' $StepSeconds { $script:ui.Press('Back to match') }
    Wait-Until 'the estimate to reopen with its original price' $StepSeconds {
        $script:ui.ShowsParts($text, [string[]] ('Hi Alex,', 'The first estimate for 400 copies of Field Notes is USD 800.'))
    }
    Wait-Until 'the inline reply button after opening the estimate' $StepSeconds {
        $script:ui.ReaderAction(('Reply to latest ' + [char]0xB7 + ' Work'), 'ConversationReply', $true)
    }
    Wait-Until 'a Work reply that answers the correction' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', "Re: $subject") -and
            $script:ui.AreaHolds('Message being answered', [string[]] ('The new quote is USD 650'))
    }
    if ($script:ui.AreaHolds('Message being answered', [string[]] ('USD 800'))) {
        throw 'Reply used the earlier price from the search result.'
    }
    Close-Reply
}

function Test-OpenContactConversation {
    # The price search contains only the quote. The earlier Work message must open outside that result.
    if ($script:ui.Shows($button, 'Show context sidebar')) {
        Wait-Until 'the context sidebar from the quote' $StepSeconds { $script:ui.Press('Show context sidebar') }
    }
    $title = 'Press proof timing'
    $body = [string[]] ('both proofs together on Tuesday')
    Wait-Until 'the earlier conversation from Work' $StepSeconds {
        $script:ui.Shows($text, 'Recent in Work') -and $script:ui.PressHistory($title)
    }
    Wait-Until 'Open conversation in the preview' $StepSeconds {
        $script:ui.AreaHolds('Conversation, newest message first', $body) -and $script:ui.Press('Open conversation')
    }
    Wait-Until 'the same message and Work reply action in the reader' $StepSeconds {
        $script:ui.Absent($button, 'Close conversation') -and $script:ui.AreaHolds($title, $body) -and
            $script:ui.ReaderAction(('Reply ' + [char]0xB7 + ' Work'), 'ConversationReply')
    }
    Wait-Until 'a Work reply to the previewed message' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', "Re: $title") -and
            $script:ui.AreaHolds('Message being answered', $body)
    }
    Wait-Until 'Close on the untouched reply' $StepSeconds { $script:ui.Press('Close', 'CloseComposer') }
    Wait-Until 'Back from the same conversation' $StepSeconds {
        $script:ui.Absent($edit, 'Message') -and $script:ui.AreaHolds($title, $body) -and $script:ui.Press('Back to the list')
    }
    $target = [string[]] ($title, 'Mailbox alex@northwind.example')
    Wait-Until 'the opened Work conversation selected and focused' $StepSeconds {
        $script:ui.RowSelected($target) -and $script:ui.FocusedQuote($false, $target)
    }
}

function Open-Quote {
    $try = @{ Count = 0; Clock = $null }
    Wait-Until 'the work quote to open' $StepSeconds {
        if ($script:ui.Shows($button, 'Back to the list')) { return $true }
        # A click can get lost while the window comes to the front. Leave time for the message to open before another one.
        if (($null -eq $try.Clock -or $try.Clock.Elapsed.TotalSeconds -ge 10) -and $script:ui.OpenRow($quote)) {
            $try.Count++
            $try.Clock = [Diagnostics.Stopwatch]::StartNew()
        }
        return $false
    }
    if ($try.Count -gt 1) { Write-Warning "The quote opened after $($try.Count) attempts." }

    # The rows also contain subjects and previews. Once the list is gone, only the reader can show these.
    Wait-Until 'the list to give way to the reader' $StepSeconds { $script:ui.Absent($list, 'Conversations') }
    Wait-Until 'the subject in the reader' $StepSeconds { $script:ui.Shows($text, $subject) }
    Wait-Until 'the sender in the reader' $StepSeconds { $script:ui.Shows($text, 'Maya Patel <maya@paper.example>') }
    Wait-Until 'the corrected price in the reader' $StepSeconds {
        $script:ui.ShowsParts($text, [string[]] ('Hi Alex,', 'The new quote is USD 650 for all 400 copies, including delivery.'))
    }
    Wait-Until 'the attachment in the reader' $StepSeconds { $script:ui.Exists($button, 'Save print-quote.txt') }
}

function Test-EarlierQuote {
    $estimate = 'The first estimate for 400 copies of Field Notes is USD 800.'
    Wait-Until 'Tab to reach the first estimate directly' $StepSeconds { $script:ui.ReachEarlier($subject, $estimate) }
    Wait-Until 'Space on the folded estimate' $StepSeconds { $script:ui.EarlierKey($estimate, $false, 'Space') }
    # The folded preview also contains the estimate. Check the expanded heading and its focus before folding it back.
    Wait-Until 'the expanded estimate to stay focused for Space' $StepSeconds {
        $script:ui.ShowsParts($text, [string[]] ('Hi Alex,', $estimate)) -and
            $script:ui.EarlierKey('Maya Patel <maya@paper.example>', $true, 'Space')
    }
    Wait-Until 'the corrected price to return with the first estimate focused for R' $StepSeconds {
        $script:ui.ShowsParts($text, [string[]] ('Hi Alex,', 'The new quote is USD 650 for all 400 copies, including delivery.')) -and
            $script:ui.EarlierKey($estimate, $false, 'R')
    }
}

function Open-Reply([switch] $Keyboard, [switch] $SkipPicture) {
    if ($Keyboard) { Test-EarlierQuote }
    else {
        Wait-Until 'the direct Reply and Forward buttons below the quote' $StepSeconds {
            $script:ui.ReaderActions(('Reply ' + [char]0xB7 + ' Work'), $false)
        }
        Wait-Until 'the inline reply button' $StepSeconds {
            $script:ui.ReaderAction(('Reply ' + [char]0xB7 + ' Work'), 'ConversationReply')
        }
    }
    Assert-WorkReply
    if (-not $Keyboard -and -not $SkipPicture) { Save-Screenshot 'reply' }
    Wait-Until 'the reply to stay addressed to Maya from the work address' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', "Re: $subject")
    }
}

function Assert-WorkReply([string] $DraftSubject, [string] $DraftBody) {
    # The personal mailbox knows Maya too, so the sender is what tells a right reply from a wrong one.
    $from = 'alex@northwind.example'
    if ($DraftSubject) {
        Wait-Until 'the saved subject and body in the focused Work reply to Maya' $StepSeconds {
            if ($script:ui.Shows($button, 'Edit draft') -or $script:ui.Shows($text, 'Choose a draft')) {
                throw 'The only draft on the unchanged quote should open without a prompt.'
            }
            $script:ui.Writes($from, 'maya@paper.example', $DraftSubject, $DraftBody) -and $script:ui.Shows($text, 'Draft saved')
        }
    } else {
        Wait-Until 'a reply from the work address to Maya' $StepSeconds { $script:ui.Writes($from, 'maya@paper.example', "Re: $subject") }
    }

    # The message being answered is there without a click, with its sender, price and question. The focus stays in the draft.
    Wait-Until 'the corrected quote above the reply' $StepSeconds {
        $script:ui.AreaHolds('Message being answered', [string[]] ('Hi Alex,',
            'The new quote is USD 650 for all 400 copies, including delivery.',
            'Could you confirm whether you want to go ahead by Friday?'))
    }
    Wait-Until 'the sender of the message being answered' $StepSeconds {
        $script:ui.AreaHolds('Message being answered', [string[]] ('Maya Patel <maya@paper.example>'))
    }
    if ($script:ui.AreaHolds('Message being answered', [string[]] ('USD 800'))) { throw 'The first estimate also shows above the reply.' }
    Wait-Until 'the reply header actions' $StepSeconds {
        $script:ui.Shows($button, 'Hide original') -and $script:ui.Shows($button, 'Show 1 earlier message') -and
            $script:ui.Shows($button, 'Add Cc and Bcc')
    }
    # Both stay in the toolbar. Schedule is named in full even when it shows only its icon.
    Wait-Until 'Schedule sending and More send options beside Send' $StepSeconds {
        $script:ui.Shows($button, $schedule) -and $script:ui.Shows($button, 'More send options')
    }
    # The signature has this name too, but only inside the message field.
    Wait-Until 'the name beside the sending address' $StepSeconds { $script:ui.Shows($text, 'Alex Chen') }
    Wait-Until 'the work mailbox beside the sending address' $StepSeconds { $script:ui.Shows($text, 'Mailbox Work') }
    if (-not $DraftSubject) {
        Wait-Until 'Send and Send & Done disabled for a signature alone' $StepSeconds {
            $script:ui.Disabled('Send') -and $script:ui.Disabled('More send options')
        }
    }

    # The editor loads more after it opens, which can move its fields. The picture waits until they stay in place.
    $still = @{ Layout = $null; Clock = $null }
    Wait-Until 'the reply to settle' $StepSeconds {
        $layout = $script:ui.EditorLayout($from)
        if (-not $layout) { $still.Layout = $null; return $false }
        if ($layout -ne $still.Layout) {
            $still.Layout = $layout
            $still.Clock = [Diagnostics.Stopwatch]::StartNew()
            return $false
        }
        return $still.Clock.Elapsed.TotalSeconds -ge 2
    }
    $fields = $still.Layout.Split(' ')
    for ($i = 1; $i -lt 4; $i++) {
        $top = [double[]] $fields[$i - 1].Split(',')
        $bottom = [double[]] $fields[$i].Split(',')
        if ($top[1] + $top[3] -gt $bottom[1] + 1) { throw 'From, To, Subject and Message must use separate lines.' }
    }
    Wait-Until 'the original above the editor, with no overlap' $StepSeconds { $script:ui.ReplyBelow('Message being answered') }
}

# Cancel leaves the untouched reply without a time and returns to its text.
function Test-ScheduleButton {
    Wait-Until 'the button that schedules the reply' $StepSeconds { $script:ui.Press($schedule) }
    Wait-Until 'the date and time to send at' $StepSeconds {
        $script:ui.Shows($button, 'Set') -and $script:ui.Shows($button, 'Cancel')
    }
    Wait-Until 'Cancel in the time dialog' $StepSeconds { $script:ui.Press('Cancel') }
    Wait-Until 'the focused reply, still without a send time' $StepSeconds {
        $script:ui.Absent($button, 'Set') -and $script:ui.Shows($button, $schedule) -and $script:ui.Disabled('Send') -and
            $script:ui.Writes('alex@northwind.example', 'maya@paper.example', "Re: $subject")
    }
}

function Test-ReplySources {
    $original = 'Original message'
    $conversation = 'Conversation, newest message first'
    $corrected = [string[]] ('Hi Alex,', 'The new quote is USD 650 for all 400 copies, including delivery.')
    $estimate = [string[]] ('Hi Alex,', 'The first estimate for 400 copies of Field Notes is USD 800.')

    # The last two places are the subject and the message, each as left, top, width and height.
    function Get-Heights {
        $layout = $script:ui.EditorLayout('alex@northwind.example')
        if (-not $layout) { return [double[]] (0, 0) }
        return [double[]] ($layout.Split(' ')[-2, -1] | ForEach-Object { $_.Split(',')[3] })
    }
    # Hiding the message being answered gives its room to the draft, and showing it takes back no more than that.
    $answered = 'Message being answered'
    $script:both = [double[]] (0, 0)
    Wait-Until 'usable room for the draft below the original' $StepSeconds {
        $script:both = Get-Heights
        $script:both[0] -gt 0 -and $script:both[1] -ge 3 * $script:both[0]
    }
    Wait-Until 'the button that hides the original' $StepSeconds { $script:ui.Press('Hide original') }
    Wait-Until 'the draft to use the room of the original' $StepSeconds {
        $script:ui.Shows($button, 'Show original') -and (Get-Heights)[1] -ge $script:both[1] + 2 * $script:both[0]
    }
    if ($script:ui.AreaHolds($answered, $corrected)) { throw 'The hidden original is still on screen.' }
    Wait-Until 'the button that brings back the original' $StepSeconds { $script:ui.Press('Show original') }
    Wait-Until 'the original above the draft as before' $StepSeconds {
        $script:ui.Shows($button, 'Hide original') -and $script:ui.AreaHolds($answered, $corrected) -and
            [Math]::Abs((Get-Heights)[1] - $script:both[1]) -le 2
    }

    Wait-Until 'the conversation and original file to sit above the editable reply' $StepSeconds {
        $script:ui.ReplySourceBar()
    }
    Wait-Until 'the attachment on the original' $StepSeconds { $script:ui.Press('Preview print-quote.txt') }
    Wait-Until 'the corrected price without leaving the reply' $StepSeconds {
        $script:ui.PreviewHolds('Text of print-quote.txt', ('400 copies ' + [char]0x2014 + ' USD 650'))
    }
    Wait-Until 'close the original attachment' $StepSeconds { $script:ui.Press('Close preview') }
    Wait-Until 'the reply below the original after the preview' $StepSeconds {
        $script:ui.Absent($button, 'Close preview') -and $script:ui.ReplyBelow($answered)
    }

    # Both ways to check the thread should return to the field being edited.
    Wait-Until 'focus in Subject' $StepSeconds { $script:ui.FocusReplyField('Subject') }
    Wait-Until 'conversation from Subject' $StepSeconds { $script:ui.ReplyShortcut($true, 'Subject') }
    Wait-Until 'both prices from Subject' $StepSeconds { $script:ui.ComparesQuotes($conversation) }
    Wait-Until 'Esc from the conversation' $StepSeconds { $script:ui.Escape($conversation) }
    Wait-Until 'focus back in Subject' $StepSeconds { $script:ui.FocusedEdit('Subject', "Re: $subject") }
    Wait-Until 'Ctrl+Shift+H on the draft close button' $StepSeconds { $script:ui.ConversationFromClose() }
    Wait-Until 'conversation with the close button hidden' $StepSeconds {
        $script:ui.ComparesQuotes($conversation) -and $script:ui.CanReturnToDraft()
    }
    Wait-Until 'Esc after opening history from the close button' $StepSeconds { $script:ui.Escape($conversation) }
    Wait-Until 'Subject still focused' $StepSeconds { $script:ui.FocusedEdit('Subject', "Re: $subject") }
    Wait-Until 'focus in To' $StepSeconds { $script:ui.FocusReplyField('To') }
    Wait-Until 'original from To' $StepSeconds { $script:ui.ReplyShortcut($false, 'To') }
    Wait-Until 'corrected price from To' $StepSeconds { $script:ui.AreaHolds($original, $corrected) }
    Wait-Until 'Esc from the original' $StepSeconds { $script:ui.Escape($original) }
    Wait-Until 'focus back in To' $StepSeconds { $script:ui.FocusedEdit('To', 'maya@paper.example') }
    Wait-Until 'focus in the reply body' $StepSeconds { $script:ui.FocusReplyField('Message') }

    # One step from the reply to both quotes.
    Wait-Until 'the button that shows the conversation' $StepSeconds { $script:ui.Press('Show 1 earlier message') }
    Wait-Until 'the two quote previews above the draft' $StepSeconds {
        $script:ui.ComparesQuotes($conversation) -and $script:ui.ReplyBelow($conversation)
    }
    Wait-Until 'one way back to the draft' $StepSeconds { $script:ui.CanReturnToDraft() }
    Save-Screenshot 'conversation'
    # The file opens from the comparison, and closing it leaves both quotes and the draft in place.
    Wait-Until 'the file of the corrected quote' $StepSeconds { $script:ui.Press('Preview print-quote.txt') }
    Wait-Until 'the corrected price in that file' $StepSeconds {
        $script:ui.PreviewHolds('Text of print-quote.txt', ('400 copies ' + [char]0x2014 + ' USD 650'))
    }
    Wait-Until 'Close preview beside the draft' $StepSeconds { $script:ui.Press('Close preview') }
    Wait-Until 'both quotes after the preview' $StepSeconds {
        $script:ui.Absent($button, 'Close preview') -and $script:ui.ComparesQuotes($conversation)
    }
    Wait-Until 'both messages to unfold' $StepSeconds { $script:ui.UnfoldAll($conversation, 'Maya Patel <maya@paper.example>') }
    Wait-Until 'the corrected quote in the conversation' $StepSeconds { $script:ui.AreaHolds($conversation, $corrected) }
    Wait-Until 'the first estimate in the conversation' $StepSeconds { $script:ui.AreaHolds($conversation, $estimate) }
    Assert-BackInReply $conversation

    Wait-Until 'Ctrl+Shift+H in the reply' $StepSeconds { $script:ui.ReplyShortcut($true) }
    Wait-Until 'both prices when opened from the keyboard' $StepSeconds { $script:ui.ComparesQuotes($conversation) }
    Wait-Until 'the button that returns to the draft' $StepSeconds { $script:ui.Press('Back to draft') }
    Wait-Until 'body focus after Back to draft' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', "Re: $subject")
    }

    # The original is the corrected quote alone. With it already above the draft, the keys open it in full.
    Wait-Until 'Ctrl+Shift+O in the reply' $StepSeconds { $script:ui.ReplyShortcut($false) }
    Wait-Until 'the corrected quote as the original' $StepSeconds { $script:ui.AreaHolds($original, $corrected) }
    if ($script:ui.AreaHolds($original, $estimate)) { throw 'The original also shows the first estimate.' }
    Save-Screenshot 'original'

    # Each view leads to the other in the same dialog, and one Esc still returns to the reply.
    Wait-Until 'the button that reviews the conversation' $StepSeconds { $script:ui.Press('Review conversation') }
    Wait-Until 'the conversation in place of the original' $StepSeconds { $script:ui.AreaHolds($conversation, $corrected) }
    Wait-Until 'the button that returns to the original' $StepSeconds { $script:ui.Press('View original') }
    Wait-Until 'the original in place of the conversation' $StepSeconds { $script:ui.AreaHolds($original, $corrected) }
    Assert-BackInReply $original
}

function Assert-BackInReply([string] $Area) {
    Wait-Until "Esc in $Area" $StepSeconds { $script:ui.Escape($Area) }
    Wait-Until 'the dialog to close' $StepSeconds {
        $script:ui.Absent($text, 'Conversation') -and $script:ui.Absent($text, 'Original message')
    }
    Wait-Until 'the focused reply from the work address' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', "Re: $subject")
    }
}

function Close-Reply([switch] $Saved) {
    $label = if ($Saved) { 'Save and close' } else { 'Close' }
    Wait-Until "the reply action $label" $StepSeconds { $script:ui.Press($label, 'CloseComposer') }
    Wait-Until 'the reply to close' $StepSeconds { $script:ui.Absent($edit, 'Message') }
    Wait-Until 'the quote to come back' $StepSeconds {
        $script:ui.Shows($button, 'Back to the list') -and $script:ui.Shows($text, 'Maya Patel <maya@paper.example>')
    }
}

function Open-ArchivedQuote {
    $script:ui.Maximize()
    Wait-Until 'the wide list after the archive test' $StepSeconds { $script:ui.Shows($button, 'Show reading pane') }
    Wait-Until 'Search after archiving the work quote' $StepSeconds { $script:ui.Press('Search') }
    Wait-Until 'the quote query in all mail' $StepSeconds { $script:ui.SearchQuote($false, $false) }
    Wait-Until 'the archived quote in search results' $StepSeconds { $script:ui.ShowsParts($row, $quote) }
    Open-Quote
}

function Test-InboxDraft([string] $DraftSubject, [string] $DraftBody) {
    # No conversation has been loaded on this visit. Back must return to the list.
    Stop-Spoke
    Start-Spoke -Sample
    Assert-SampleInbox $StartSeconds
    $script:ui.Maximize()
    $saved = [string[]] ($quote + ('Draft ' + [char]0xB7 + ' ' + $subject))
    Wait-Until 'the saved Work quote selected in the inbox without a reader' $StepSeconds {
        $script:ui.RowSelected($saved) -and $script:ui.FocusedQuote($false, $saved) -and
            $script:ui.Shows($button, 'Show reading pane') -and $script:ui.Absent($button, 'Back to the list')
    }
    Wait-Until 'the inbox command palette' $StepSeconds { $script:ui.Press('Commands and shortcuts') }
    Wait-Until 'Open draft in the palette' $StepSeconds { $script:ui.Shows($row, 'Open draft') }
    # Palette items can be too narrow for the inbox row click helper.
    $window = [System.Windows.Automation.AutomationElement]::FromHandle($script:app.MainWindowHandle)
    $name = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, 'Open draft')
    $type = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,
        [System.Windows.Automation.ControlType]::ListItem)
    $command = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.AndCondition]::new($name, $type))
    $command.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Wait-Until 'Run with Open draft selected' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Open draft')) -and $script:ui.Press('Run')
    }
    Assert-WorkReply $DraftSubject $DraftBody
    Wait-Until 'Save and close the inbox draft' $StepSeconds { $script:ui.Press('Save and close', 'CloseComposer') }
    Wait-Until 'the selected inbox row after closing the draft' $StepSeconds {
        $script:ui.Absent($edit, 'Message') -and $script:ui.Absent($button, 'Back to the list') -and
            $script:ui.RowSelected($saved) -and $script:ui.FocusedQuote($false, $saved)
    }
}

function Test-QueuedReply([string] $DraftSubject, [string] $DraftBody) {
    if ($script:app.ProcessName -ne 'SpokeSample') { throw 'Scheduling requires the sample program.' }
    # The picker starts at 8 AM tomorrow. Check both the editor and the confirmation
    # before queuing anything. Match the date separately from the localized AM marker.
    $tomorrow = [DateTime]::Today.AddDays(1)
    $date = $tomorrow.ToShortDateString()
    Wait-Until 'Schedule sending on the saved Work reply' $StepSeconds { $script:ui.Press($schedule) }
    Wait-Until 'Set in the send time dialog' $StepSeconds { $script:ui.Press('Set') }
    Wait-Until 'the saved reply scheduled for tomorrow morning' $StepSeconds {
        $script:ui.ShowsParts($button, [string[]] @('Change send time, ', $date, '8:00')) -and
            $script:ui.Shows($text, 'Draft saved') -and
            $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $DraftBody) -and
            $script:ui.Press('Schedule')
    }
    Wait-Until 'the scheduled send confirmation for Maya' $StepSeconds {
        $script:ui.Shows($text, 'To maya@paper.example') -and $script:ui.Shows($text, "Subject $DraftSubject") -and
            $script:ui.ShowsParts($text, [string[]] @('Sends ', $date, '8:00')) -and $script:ui.Shows($button, 'Cancel')
    }
    # The confirmation's default button has the same name as the button behind it.
    Send-SpokeKeys '{ENTER}'
    $queued = [string[]] @('Reply queued', $date, '8:00', 'To maya@paper.example', 'From alex@northwind.example')
    Wait-Until 'the queued reply on the Work quote' $StepSeconds {
        $script:ui.Absent($edit, 'Message') -and $script:ui.ShowsParts($text, $queued) -and $script:ui.Press('Back to the list')
    }
    Assert-SampleInbox $StepSeconds
    Wait-Until 'the scheduled reply marked only on the Work quote' $StepSeconds {
        $script:ui.ShowsParts($row, $queuedQuote) -and
            $script:ui.RowAbsent([string[]] ($weekend + 'Reply in Outbox'))
    }
    Open-Quote
    Wait-Until 'Change time beside the same queued reply after reopening the quote' $StepSeconds {
        $script:ui.ShowsParts($text, $queued) -and $script:ui.Shows($button, 'Cancel and edit') -and $script:ui.Press('Change time')
    }

    # A queued reply moves relative to its own time. The choices from today are only for drafts.
    Wait-Until 'an hour later than the queued time in Change time' $StepSeconds {
        $script:ui.ShowsParts($text, [string[]] @('Scheduled for ', $date, '8:00')) -and
            $script:ui.Disabled('Save') -and $script:ui.Press('+1 hour')
    }
    Wait-Until 'Save after choosing an hour later' $StepSeconds { $script:ui.Press('Save') }
    $hourLater = [string[]] @('Reply queued', $date, '9:00', 'To maya@paper.example', 'From alex@northwind.example')
    Wait-Until 'the same queued reply at 9:00 instead of 8:00' $StepSeconds {
        $script:ui.Absent($button, '+1 hour') -and $script:ui.HiddenParts($text, $queued) -and
            $script:ui.ShowsParts($text, $hourLater) -and $script:ui.Press('Change time')
    }
    # Reopening starts from the new time. A day later also moves the replacement ticket.
    $dayAfter = $tomorrow.AddDays(1).ToShortDateString()
    Wait-Until 'a day later than the new time in the reopened Change time' $StepSeconds {
        $script:ui.ShowsParts($text, [string[]] @('Scheduled for ', $date, '9:00')) -and
            $script:ui.Disabled('Save') -and $script:ui.Press('+1 day')
    }
    Wait-Until 'Save after choosing a day later' $StepSeconds { $script:ui.Press('Save') }
    $dayLater = [string[]] @('Reply queued', $dayAfter, '9:00', 'To maya@paper.example', 'From alex@northwind.example')
    Wait-Until 'the new date on the queued reply before Cancel and edit' $StepSeconds {
        $script:ui.Absent($button, '+1 day') -and $script:ui.HiddenParts($text, $hourLater) -and
            $script:ui.ShowsParts($text, $dayLater) -and $script:ui.Press('Cancel and edit')
    }
    # Cancel and edit withdraws the ticket, keeping the chosen time as a draft setting.
    $keptTime = [string[]] @('Change send time, ', $dayAfter, '9:00')
    Wait-Until 'the unsent draft to retain its new time' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $DraftBody) -and
            $script:ui.Shows($text, 'Draft saved') -and $script:ui.Shows($button, 'Schedule') -and
            $script:ui.PressParts($keptTime)
    }
    Wait-Until 'the quick choice for a week from today on the draft' $StepSeconds { $script:ui.Press('In a week') }
    Wait-Until 'Set after choosing next week' $StepSeconds { $script:ui.Press('Set') }
    $restoredTime = [string[]] @('Change send time, ', $tomorrow.AddDays(6).ToShortDateString(), '8:00')
    Wait-Until 'the same draft with next week as its time' $StepSeconds {
        $script:ui.Absent($button, 'Set') -and $script:ui.HiddenParts($button, $keptTime) -and
            $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $DraftBody) -and
            $script:ui.Shows($text, 'Draft saved') -and $script:ui.Shows($button, 'Schedule') -and
            $script:ui.PressParts($restoredTime)
    }
    Wait-Until 'Remove time on the draft' $StepSeconds { $script:ui.Press('Remove time') }
    Wait-Until 'a saved draft without a schedule' $StepSeconds {
        $script:ui.HiddenParts($button, $restoredTime) -and $script:ui.Shows($button, 'Send') -and
            $script:ui.Shows($text, 'Draft saved')
    }
    Assert-WorkReply $DraftSubject $DraftBody
    Write-Output 'Passed: Change time moved the queued reply by an hour, then a day. Cancel and edit restored the draft to Maya. In a week and Remove time kept the edits.'
}

function Test-SendAndDone([string] $DraftSubject, [string] $DraftBody) {
    if ($script:app.ProcessName -ne 'SpokeSample') { throw 'Send & Done requires the sample program.' }
    Wait-Until 'the combined sample inbox before Send & Done' $StepSeconds { Test-CombinedScope }
    Open-Quote
    Wait-Until 'the saved reply on the Work quote' $StepSeconds {
        $script:ui.Press('Open draft', 'OpenConversationDraft')
    }
    Assert-WorkReply $DraftSubject $DraftBody

    # A fresh edit distinguishes the withdrawn reply from the draft opened above.
    Wait-Until 'the saved Work reply to have focus after loading the original' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $DraftBody)
    }
    Send-SpokeKeys '^{END} +chen'
    $typed = $DraftBody + ' Chen'
    Wait-Until 'Ctrl+Shift+Enter in the edited Work reply to Maya' $StepSeconds {
        $script:ui.SendQuoteAndDone($DraftSubject, $typed)
    }
    # No confirmation key, screenshot or layout wait during the send window.
    Wait-Until 'Send & Done queued with Undo send and list focus for Z' $StepSeconds {
        $script:ui.UndoQuoteSend($queuedQuote)
    }
    Wait-Until 'Z to restore the focused Work reply with the typed text' $StepSeconds {
        $script:ui.Shows($text, 'Undone.') -and $script:ui.Absent($button, 'Undo send') -and
            $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $typed)
    }

    # Keep the original draft for the archive and restart checks. Send & Done
    # left the reader, so Back from the withdrawn reply returns to the list.
    Wait-Until 'the original text to be saved again' $StepSeconds {
        $script:ui.WriteQuoteDraft($DraftSubject, $DraftBody) -and $script:ui.Shows($text, 'Draft saved')
    }
    Wait-Until 'Save and close the withdrawn reply' $StepSeconds { $script:ui.Press('Save and close', 'CloseComposer') }
    Wait-Until 'the unchanged Work conversation in the sample inbox' $StepSeconds {
        $script:ui.Absent($edit, 'Message') -and $script:ui.ShowsParts($row, $quote) -and
            $script:ui.RowAbsent($queuedQuote) -and (Test-CombinedScope)
    }

    Send-SpokeKeys '^k'
    Send-SpokeKeys 'go to outbox' -InPalette
    Wait-Until 'Go to Outbox selected in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Go to Outbox'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'an empty Outbox across both sample mailboxes' $StepSeconds {
        $script:ui.Shows($text, 'Nothing is waiting to send.') -and (Test-CombinedScope)
    }
    Send-SpokeKeys '^k'
    Send-SpokeKeys 'go to inbox' -InPalette
    Wait-Until 'Go to Inbox selected in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Go to Inbox'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Assert-SampleInbox $StepSeconds
    Write-Output 'Passed: Ctrl+Shift+Enter queued Send & Done without confirmation. Z restored the edited Work reply and Outbox was empty.'
}

# A newer Personal reply to Maya puts the Work draft second in Drafts. It returns to the inbox row it started from.
function Add-PersonalDraft {
    $marked = [string[]] ($weekend + ('Draft ' + [char]0xB7 + ' ' + $weekend[0]))
    Send-SpokeKeys 'j' -OnRow $quote
    Send-SpokeKeys 'r' -OnRow $weekend
    Wait-Until 'a focused Personal reply below its original' $StepSeconds {
        $script:ui.AreaHolds('Message being answered', [string[]] @('Want to meet a little earlier for coffee?')) -and
            $script:ui.Writes('alex@harbor.example', 'maya@paper.example', "Re: $($weekend[0])")
    }
    # An untouched reply is not saved. A digit is no mail shortcut, should the focus move.
    Send-SpokeKeys '9'
    Wait-Until 'the Personal draft to be saved' $StepSeconds { $script:ui.Shows($text, 'Draft saved') }
    Wait-Until 'Esc in the Personal draft' $StepSeconds { $script:ui.Escape('Message editor') }
    Wait-Until 'the Personal conversation marked with its draft' $StepSeconds {
        $script:ui.Absent($edit, 'Message') -and $script:ui.RowSelected($marked) -and $script:ui.FocusedQuote($false, $marked)
    }
}

# Closing a draft opened from Drafts returns to its row, where Enter opens the saved version again.
# The Work draft starts second and an edit moves it first, so neither the first row nor the old position can stand in for it.
function Test-SavedDraftReturn([string] $DraftSubject, [string] $DraftBody) {
    $draft = [string[]] ('maya@paper.example', $DraftSubject, 'Mailbox alex@northwind.example')
    $other = [string[]] ('maya@paper.example', "Re: $($weekend[0])", 'Mailbox alex@harbor.example')
    $edited = $DraftBody + ' Chen'
    Add-PersonalDraft
    Send-SpokeKeys '^k' -OnRow $weekend
    Send-SpokeKeys 'go to drafts' -InPalette
    Wait-Until 'Go to Drafts selected in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Go to Drafts'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    # Opening Drafts only focuses its first row. J selects the next one.
    Wait-Until 'focus on the newer Personal draft above the Work draft' $StepSeconds {
        $script:ui.DraftRows($other, $draft, -1)
    }
    Send-SpokeKeys 'j' -FocusOnly $other
    Send-SpokeKeys '{ENTER}' -OnRow $draft
    Wait-Until 'the Work draft opened from Drafts' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $DraftBody)
    }

    # Without an edit the order stays. A fallback to the first row would land on the Personal draft.
    Wait-Until 'Esc in the unchanged draft' $StepSeconds { $script:ui.Escape('Message editor') }
    Wait-Until 'the Work draft selected and focused in the second row' $StepSeconds {
        $script:ui.RowSelected($draft) -and $script:ui.FocusedQuote($false, $draft) -and $script:ui.DraftRows($other, $draft, 1)
    }
    Send-SpokeKeys '{ENTER}' -OnRow $draft
    Wait-Until 'the unchanged Work draft to reopen' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $DraftBody)
    }

    # Save a new version, so Enter on the returned row cannot pass with the text opened above.
    # Drafts sort by the second of their last save. Make this one later than the Personal draft.
    Start-Sleep -Milliseconds 1100
    Wait-Until 'the edited Work draft to be saved' $StepSeconds {
        $script:ui.WriteQuoteDraft($DraftSubject, $edited) -and $script:ui.Shows($text, 'Draft saved')
    }
    Wait-Until 'focus in the edited message' $StepSeconds { $script:ui.FocusReplyField('Message') }
    Wait-Until 'Esc in the edited draft' $StepSeconds { $script:ui.Escape('Message editor') }
    # The edit moved the draft up. Keeping the old position would land on the Personal draft.
    Wait-Until 'the edited Work draft selected and focused above the Personal draft' $StepSeconds {
        $script:ui.RowSelected($draft) -and $script:ui.FocusedQuote($false, $draft) -and $script:ui.DraftRows($draft, $other, 0)
    }
    Send-SpokeKeys '{ENTER}' -OnRow $draft
    Wait-Until 'Enter on the returned row to reopen the edited Work draft' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $edited)
    }

    # Later steps expect the original text, no other draft and the inbox.
    Wait-Until 'the original draft text to be saved again' $StepSeconds {
        $script:ui.WriteQuoteDraft($DraftSubject, $DraftBody) -and $script:ui.Shows($text, 'Draft saved')
    }
    Wait-Until 'Save and close the restored draft' $StepSeconds { $script:ui.Press('Save and close', 'CloseComposer') }
    Send-SpokeKeys 'j' -OnRow $draft
    Send-SpokeKeys '{DELETE}' -OnRow $other -KeepDraft $draft
    Wait-Until 'only the Work draft left in Drafts' $StepSeconds {
        $script:ui.Shows($text, 'Draft discarded.') -and $script:ui.DraftRows($draft, $null, -1)
    }
    Send-SpokeKeys '^k'
    Send-SpokeKeys 'go to inbox' -InPalette
    Wait-Until 'Go to Inbox selected in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Go to Inbox'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Assert-SampleInbox $StepSeconds
    Wait-Until 'the Personal conversation without a draft again' $StepSeconds {
        $script:ui.RowAbsent([string[]] ($weekend + ('Draft ' + [char]0xB7)))
    }
    Write-Output 'Passed: closing a saved draft with Esc or Back returns to its row below a newer Personal draft and after moving above it, and Enter reopens the edited Work reply.'
}

function Test-OpenConversationDraft {
    $script:ui.Maximize()
    Wait-Until 'a reader without a saved draft' $StepSeconds {
        $script:ui.Shows($button, 'Back to the list') -and $script:ui.Absent($button, 'Open draft')
    }
    Open-Reply -SkipPicture

    $draftSubject = 'Re: Field Notes print run - delivery date'
    $draftBody = "Hi Maya,`n`nThanks for the revised quote. Could you deliver all 400 copies by June 12?`n`nAlex"
    Wait-Until 'the edited subject and message in the Work reply' $StepSeconds {
        $script:ui.WriteQuoteDraft($draftSubject, $draftBody)
    }
    Wait-Until 'the quote draft to be saved' $StepSeconds { $script:ui.Shows($text, 'Draft saved') }
    Close-Reply -Saved
    Wait-Until 'Open draft on the original quote in the reader' $StepSeconds {
        $script:ui.Shows($text, $subject) -and $script:ui.Press('Open draft', 'OpenConversationDraft')
    }
    Assert-WorkReply $draftSubject $draftBody
    Wait-Until 'the reopened draft to retain both edits after the original loads' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $draftSubject, $draftBody)
    }
    # Return from the conversation to the same field, even for a saved
    # reply whose subject and body no longer match a freshly composed one.
    Wait-Until 'focus in the edited subject' $StepSeconds { $script:ui.FocusReplyField('Subject') }
    Wait-Until 'history from the edited subject' $StepSeconds { $script:ui.ReplyShortcut($true, 'Subject') }
    Wait-Until 'the conversation above the saved reply' $StepSeconds { $script:ui.ReplyBelow('Conversation, newest message first') }
    Send-SpokeKeys '{ENTER}'
    Wait-Until 'Enter to restore the edited subject' $StepSeconds {
        $script:ui.FocusedEdit('Subject', $draftSubject) -and $script:ui.ReplyBelow('Message being answered')
    }
    Wait-Until 'focus in the saved body' $StepSeconds { $script:ui.FocusReplyField('Message') }
    Wait-Until 'history from the saved body' $StepSeconds { $script:ui.ReplyShortcut($true) }
    Wait-Until 'the conversation above the saved body' $StepSeconds { $script:ui.ReplyBelow('Conversation, newest message first') }
    Send-SpokeKeys '^k'
    Wait-Until 'Back to reply selected before sending or composing' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Back to reply', 'Enter or R'))
    }
    Send-SpokeKeys 'reply' -InPalette
    Wait-Until 'the existing reply selected by name' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Back to reply', 'Enter or R'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'the same focused reply with both edits after the palette' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $draftSubject, $draftBody) -and
            $script:ui.ReplyBelow('Message being answered')
    }
    Test-QueuedReply $draftSubject $draftBody
    Close-Reply -Saved

    Test-InboxDraft $draftSubject $draftBody
    Write-Output 'Passed: the cold inbox palette opens the saved Work reply and Back returns to its row.'
    Test-SendAndDone $draftSubject $draftBody
    Test-SavedDraftReturn $draftSubject $draftBody
    Open-Quote
    Test-ArchiveAndUndo -Twice
    Write-Output 'Passed: E E Z restores the personal message and leaves the work quote archived.'

    # A cached view is not evidence that the draft survived on disk.
    Stop-Spoke
    Start-Spoke -Sample
    Wait-Until 'the personal thread without the archived work quote after restart' $StartSeconds {
        $script:ui.ShowsParts($row, $weekend) -and $script:ui.RowAbsent($quote)
    }
    Open-ArchivedQuote
    Save-Screenshot 'archived-quote'
    Wait-Until 'the saved reply on the archived conversation after restart' $StepSeconds {
        $script:ui.Press('Open draft', 'OpenConversationDraft')
    }
    Assert-WorkReply $draftSubject $draftBody
    Save-Screenshot 'reopened-draft'
    Test-SnippetInsertion $draftSubject $draftBody
    Close-Reply -Saved
}

function Test-SnippetInsertion([string] $DraftSubject, [string] $DraftBody) {
    # Append to the reopened draft, then undo so the existing journey keeps its original text.
    Wait-Until 'the saved Work draft before inserting a snippet' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $DraftBody)
    }
    Send-SpokeKeys '^{END}'
    Send-SpokeKeys '^+k'
    Wait-Until 'the Work snippet search to have keyboard focus' $StepSeconds {
        $script:ui.FocusedEdit('Find a snippet', '')
    }
    Send-SpokeKeys 'fo'
    Wait-Until 'a matching name to outrank a match in the previously selected body' $StepSeconds {
        $script:ui.FocusedEdit('Find a snippet', 'fo') -and
            $script:ui.RowSelected([string[]] @('Follow up, Just checking in.'))
    }
    # Both bodies contain "for". Backspace brings "Follow up" back into the list.
    Send-SpokeKeys 'r'
    $snippet = [string[]] @('Thank you, Thanks for the update.')
    Wait-Until 'two matching snippets, with Find a time selected' $StepSeconds {
        $script:ui.FocusedEdit('Find a snippet', 'for') -and
            $script:ui.RowSelected([string[]] @('Find a time, What time works best for you?')) -and
            $script:ui.RowAbsent([string[]] @('Follow up, Just checking in.'))
    }
    Send-SpokeKeys '{DOWN}'
    Wait-Until 'Down to select Thank you while the search keeps focus' $StepSeconds {
        $script:ui.RowSelected($snippet) -and $script:ui.FocusedEdit('Find a snippet', 'for')
    }
    Send-SpokeKeys '{BACKSPACE}'
    Wait-Until 'Thank you to stay selected when the list grows' $StepSeconds {
        $script:ui.FocusedEdit('Find a snippet', 'fo') -and
            $script:ui.Shows([SpokeTestWindow]::ListItem, 'Follow up, Just checking in. Is there anything else you need from me?') -and
            $script:ui.RowSelected($snippet)
    }
    Send-SpokeKeys '{ENTER}'
    Wait-Until 'the intended snippet appended without changing the Work draft' $StepSeconds {
        $script:ui.Absent($edit, 'Find a snippet') -and
            $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, ($DraftBody + 'Thanks for the update.'))
    }
    Send-SpokeKeys '^z'
    Wait-Until 'undo to restore and save the original draft' $StepSeconds {
        $script:ui.Writes('alex@northwind.example', 'maya@paper.example', $DraftSubject, $DraftBody) -and
            $script:ui.Shows($text, 'Draft saved')
    }
    Write-Output 'Passed: Ctrl+Shift+K finds a snippet by partial query, Down and Enter insert its text, and undo preserves the Work draft.'
}

function Test-OneClickDone([switch] $Keyboard, [switch] $Reader) {
    if ($Reader) {
        Wait-Until 'Done in the reader' $StepSeconds { $script:ui.Press('Done', 'DoneConversation') }
    } else {
        Wait-Until 'the button to return to the inbox' $StepSeconds { $script:ui.Press('Back to the list') }
        Assert-SampleInbox $StepSeconds
        Wait-Until 'the row checkmark without hovering' $StepSeconds { $script:ui.RowDone([bool]$Keyboard, $quote) }
    }
    Wait-Until 'only the Work quote to leave the inbox with Undo available' $StepSeconds {
        $script:ui.RowAbsent($quote) -and $script:ui.ShowsParts($row, $weekend) -and $script:ui.Shows($button, 'Undo')
    }
    Wait-Until 'Undo after one-click Done' $StepSeconds { $script:ui.Press('Undo') }
    Wait-Until 'the Work quote restored and selected' $StepSeconds { $script:ui.RowSelected($quote) }
    Open-Quote
}

function Test-DoubleClickDone {
    Wait-Until 'the button to return to the inbox' $StepSeconds { $script:ui.Press('Back to the list') }
    for ($attempt = 1; $attempt -le 3; $attempt++) {
        Assert-SampleInbox $StepSeconds
        Wait-Until 'Done on the first two rows' $StepSeconds { $script:ui.DoubleClickDone($quote, $weekend) }
        $landed = $script:ui.SecondDoneLanded
        $why = $script:ui.Problem
        Wait-Until 'only the work quote to leave the inbox' $StepSeconds {
            $script:ui.RowAbsent($quote) -and $script:ui.ShowsParts($row, $weekend) -and $script:ui.Shows($button, 'Undo')
        }
        Wait-Until 'Undo after the double-click' $StepSeconds { $script:ui.ClickUndo() }
        Wait-Until 'one Undo to restore the work quote with no other change' $StepSeconds {
            $script:ui.Shows($text, 'Undone.') -and $script:ui.Absent($button, 'Undo') -and
                $script:ui.RowSelected($quote) -and $script:ui.ShowsParts($row, $weekend)
        }
        if ($landed) {
            Open-Quote
            Write-Output 'Passed: a double-click on Done leaves the next row alone.'
            return
        }
    }
    throw "No second press on the next Done button within the double-click time. $why"
}

function Test-DoneRestore([switch] $Keyboard, [switch] $Reader) {
    Wait-Until 'Done on the Work conversation' $StepSeconds { $script:ui.Press('Done', 'DoneConversation') }
    Wait-Until 'the Work conversation to leave Inbox' $StepSeconds { $script:ui.RowAbsent($quote) }
    Send-SpokeKeys '^k'
    Send-SpokeKeys 'go to done' -InPalette
    Wait-Until 'Go to Done selected in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Go to Done'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'the Done row to offer Move to Inbox without Done' $StepSeconds {
        $script:ui.RowCanMoveToInbox($quote)
    }
    if ($Reader) {
        Open-Quote
        Wait-Until 'Move to Inbox in the reader without Done' $StepSeconds {
            $script:ui.ReaderMoveToInbox()
        }
    } else {
        Wait-Until 'Move to Inbox from the Done row' $StepSeconds {
            $script:ui.RowMoveToInbox([bool]$Keyboard, $quote)
        }
    }
    Wait-Until 'the restored conversation to leave Done' $StepSeconds { $script:ui.RowAbsent($quote) }
    Send-SpokeKeys '^k'
    Send-SpokeKeys 'go to inbox' -InPalette
    Wait-Until 'Go to Inbox selected in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Go to Inbox'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'the restored Work conversation in Inbox' $StepSeconds { $script:ui.ShowsParts($row, $quote) }
    Open-Quote
}

function Test-ArchiveAndUndo([switch] $Twice) {
    Wait-Until 'the button to return to the inbox' $StepSeconds { $script:ui.Press('Back to the list') }
    Assert-SampleInbox $StepSeconds
    $keys = if ($Twice) { 'E E Z' } else { 'E Z' }
    Wait-Until "the selected work quote to receive $keys" $StepSeconds {
        $script:ui.ArchiveAndUndo([bool]$Twice, $quote)
    }
    if ($Twice) {
        # Only the second archive is undone. Dropping either E would bring back the work quote.
        # The earlier receipt may not exist when the keys enqueue. Its notice and Undo
        # must be offered again before another Z can claim it.
        Wait-Until 'the personal message restored with the work archive available to undo' $StepSeconds {
            $script:ui.RowSelected($weekend) -and $script:ui.RowAbsent($quote) -and
                $script:ui.Shows($text, 'Undone. Done 1: Conversation marked done.') -and $script:ui.Shows($button, 'Undo')
        }
        # The two Maya rows share an address. The restored row, keyboard and
        # sidebar must agree on Personal even after the Undo bar resizes the list.
        Wait-Until 'keyboard focus and contact history on the restored Personal row' $StepSeconds {
            ($script:ui.Shows($button, 'Show context sidebar') -or
                ($script:ui.Shows($button, 'Compose to maya@paper.example') -and
                 $script:ui.Shows($text, 'Recent in Personal'))) -and
                $script:ui.RowSelected($weekend) -and $script:ui.RowAbsent($quote) -and
                $script:ui.Shows($text, 'Undone. Done 1: Conversation marked done.') -and $script:ui.Shows($button, 'Undo') -and
                $script:ui.FocusedQuote($false, $weekend)
        }
    } else {
        # The original list could look right even if no key was handled.
        Wait-Until "confirmation that $keys completed an undo" $StepSeconds { $script:ui.Shows($text, 'Undone.') }
        Wait-Until 'the work quote to return selected beside the personal message' $StepSeconds {
            $script:ui.RowSelected($quote) -and $script:ui.ShowsParts($row, $weekend) -and $script:ui.FocusedQuote($false, $quote)
        }
    }
}

function Test-RapidArchiveAndUndo {
    Open-Quote
    Test-ArchiveAndUndo -Twice
    # Test-ArchiveAndUndo waits for both the restored row and the fresh Undo notice.
    # Send no additional keys while the first undo is still waiting for receipts.
    Send-SpokeKeys 'z' -OnRow $weekend
    Wait-Until 'the second Z to restore the original work selection beside the personal message' $StepSeconds {
        $script:ui.Shows($text, 'Undone.') -and $script:ui.Absent($button, 'Undo') -and
            $script:ui.RowSelected($quote) -and -not $script:ui.RowSelected($weekend) -and
            $script:ui.ShowsParts($row, $weekend) -and $script:ui.FocusedQuote($false, $quote)
    }
}

function Test-FollowUps {
    $proofs = [string[]] ('Delivery window for proofs', 'Upcoming', 'Mailbox alex@northwind.example')
    $cake = [string[]] ('Birthday cake', 'Upcoming', 'Mailbox alex@harbor.example')

    Send-SpokeKeys '^k'
    Send-SpokeKeys 'go to reminders' -InPalette
    Wait-Until 'the reminders alias to select Go to Follow-ups' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Go to Follow-ups'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'both upcoming reminders with focus on the Work row' $StepSeconds {
        $script:ui.ShowsParts($row, $cake) -and $script:ui.FocusedQuote($false, $proofs)
    }
    # A folder can focus its first row without selecting it. K selects that first row.
    Send-SpokeKeys 'k'
    Wait-Until 'the Work reminder selected' $StepSeconds {
        $script:ui.RowSelected($proofs) -and $script:ui.FocusedQuote($false, $proofs)
    }
    Assert-VisibleContact 'courier@port.example'
    Wait-Until 'the upcoming reminder condition and Stop reminder button or a collapsed sidebar' $StepSeconds {
        $script:ui.Shows($button, 'Show context sidebar') -or
            ($script:ui.ShowsParts($text, 'if no reply') -and $script:ui.ShowsParts($button, 'Stop reminder '))
    }
    Save-Screenshot 'follow-ups'
    Send-SpokeKeys '^k'
    Wait-Until 'Stop reminder selected in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Stop reminder'))
    }
    Send-SpokeKeys 'done with reminder' -InPalette
    Wait-Until 'the old reminder name to find Stop reminder' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Stop reminder'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'only the Work reminder to stop and Undo to appear' $StepSeconds {
        $script:ui.Shows($text, 'Reminder stopped.') -and $script:ui.Shows($button, 'Undo') -and
            $script:ui.RowAbsent('Delivery window for proofs') -and $script:ui.RowSelected($cake)
    }
    Assert-VisibleContact 'maya@paper.example'
    Save-Screenshot 'follow-up-done'
    Send-SpokeKeys 'z'
    Wait-Until 'Z to restore the selected Work reminder beside the personal reminder' $StepSeconds {
        $script:ui.Shows($text, 'Undone.') -and $script:ui.ShowsParts($row, $cake) -and
            $script:ui.RowSelected($proofs) -and $script:ui.FocusedQuote($false, $proofs)
    }
    Assert-VisibleContact 'courier@port.example'
    Save-Screenshot 'follow-up-undone'
}

function Wait-AddressAfterReview([string]$Address) {
    if ($Direct) {
        Wait-Until 'Back from provider choices' $StepSeconds {
            $script:ui.Absent($button, 'Edit servers') -and $script:ui.Shows($button, 'Use IMAP or POP3') -and
                $script:ui.Press('Back')
        }
    }
    Wait-Until "Back to $Address" $StepSeconds {
        $script:ui.FocusedEdit('Email address', $Address) -and $script:ui.Absent($button, 'Try sample inbox')
    }
}

function Test-ServerReview {
    Wait-Until 'focus in the empty email field' $StepSeconds {
        $script:ui.FocusedEdit('Email address', '') -and $script:ui.Disabled('Continue') -and
        $script:ui.Absent($button, 'Sign in with Google') -and $script:ui.Absent($button, 'Sign in with Microsoft') -and
        $script:ui.Absent($button, 'Use IMAP or POP3')
    }
    $services = if ($Direct) { 'Gmail, Outlook, iCloud, IMAP or POP3' } else { 'iCloud, IMAP or POP3' }
    Wait-Until 'available mail services' $StepSeconds { $script:ui.Shows($text, $services) }
    Send-SpokeKeys ' '
    Wait-Until 'Continue disabled for whitespace' $StepSeconds {
        $script:ui.FocusedEdit('Email address', ' ') -and $script:ui.Disabled('Continue')
    }
    Send-SpokeKeys '^ainvalid'
    Wait-Until 'an incomplete address' $StepSeconds {
        $script:ui.FocusedEdit('Email address', 'invalid') -and $script:ui.Press('Continue')
    }
    Wait-Until 'the address error with the entry still focused' $StepSeconds {
        $script:ui.ShowsParts($text, 'Enter a complete email address.') -and $script:ui.FocusedEdit('Email address', 'invalid')
    }
    Send-SpokeKeys '^amissingdomain@{ENTER}'
    Wait-Until 'a second rejection when typing and submitting together' $StepSeconds {
        $script:ui.ShowsParts($text, 'Enter a complete email address.') -and $script:ui.FocusedEdit('Email address', 'missingdomain@')
    }
    Send-SpokeKeys '^a{BACKSPACE}'
    Wait-Until 'the cleared address' $StepSeconds {
        $script:ui.FocusedEdit('Email address', '') -and $script:ui.Disabled('Continue') -and
        $script:ui.HiddenParts($text, 'Enter a complete email address.')
    }
    Send-SpokeKeys 'sam@mail.example{ENTER}'
    if (!$Direct) {
        Wait-Until 'manual setup without a provider choice' $StepSeconds {
            $script:ui.FocusedEdit('Incoming server', '') -and $script:ui.Absent($button, 'Use IMAP or POP3')
        }
        Save-Screenshot 'server-email'
    } else {
        Wait-Until 'custom address awaiting a provider choice' $StepSeconds {
            $script:ui.Shows($text, 'sam@mail.example') -and $script:ui.Absent($button, 'Connect') -and
            $script:ui.Shows($button, 'Sign in with Google') -and $script:ui.Shows($button, 'Sign in with Microsoft') -and
            $script:ui.Shows($button, 'Use IMAP or POP3')
        }
        Save-Screenshot 'server-email'
        Wait-Until 'Use IMAP or POP3' $StepSeconds { $script:ui.Press('Use IMAP or POP3') }
    }
    Wait-Until 'manual setup with the typed address and no guessed server' $StepSeconds {
        $script:ui.FocusedEdit('Incoming server', '') -and
        $script:ui.ShowsParts($text, 'Ask your email provider for the server names') -and
        $script:ui.PreviewHolds('User name for incoming mail', 'sam@mail.example') -and
        $script:ui.PreviewHolds('User name for outgoing mail', 'sam@mail.example') -and $script:ui.Press('Back')
    }
    if ($Direct) {
        Wait-Until 'the provider choices after leaving manual setup' $StepSeconds {
            $script:ui.Shows($button, 'Use IMAP or POP3') -and $script:ui.Press('Back')
        }
    }
    Wait-Until 'Back preserving the custom address' $StepSeconds { $script:ui.FocusedEdit('Email address', 'sam@mail.example') }
    Send-SpokeKeys '^a{BACKSPACE}'
    Wait-Until 'the email address form' $StepSeconds { $script:ui.EnterSetupAddress() }
    Wait-Until 'the example address' $StepSeconds {
        $script:ui.PreviewHolds('Email address', 'sample@web.de') -and $script:ui.Press('Continue')
    }
    Wait-Until 'both suggested servers and an empty password' $StepSeconds {
        $script:ui.ShowsParts($text, 'imap.web.de', '993', 'IMAP') -and
        $script:ui.ShowsParts($text, 'smtp.web.de', '587', 'STARTTLS') -and
        $script:ui.ShowsParts($text, 'User name for both servers', 'sample@web.de') -and $script:ui.Disabled('Connect') -and
        $script:ui.HiddenParts($button, 'Use IMAP or POP3')
    }
    Wait-Until 'one Edit servers button above the focused password field' $StepSeconds { $script:ui.EditBeforePassword() }
    Save-Screenshot 'server-review'
    Wait-Until 'Edit servers without a password' $StepSeconds { $script:ui.Press('Edit servers') }
    Wait-Until 'the incoming and outgoing ports' $StepSeconds {
        $script:ui.PreviewHolds('Incoming port', '993') -and $script:ui.PreviewHolds('Outgoing port', '587')
    }
    Save-Screenshot 'server-settings'
    Wait-Until 'focus on the suggested incoming server' $StepSeconds { $script:ui.FocusedEdit('Incoming server', 'imap.web.de') }
    Send-SpokeKeys '^aimap.web.de:993{ENTER}'
    Wait-Until 'a host with a port rejected in the server field' $StepSeconds {
        $script:ui.ShowsParts($text, 'Enter the incoming server name') -and
        $script:ui.FocusedEdit('Incoming server', 'imap.web.de:993') -and $script:ui.Absent($button, 'Connect')
    }
    # Type over each rejected value without Ctrl+A.
    Send-SpokeKeys 'imap.web.de'
    Wait-Until 'the corrected server name and no warning' $StepSeconds {
        $script:ui.FocusedEdit('Incoming server', 'imap.web.de') -and $script:ui.HiddenParts($text, 'Enter the incoming server name')
    }
    Send-SpokeKeys '{TAB}{TAB}'
    Wait-Until 'the incoming port after encryption' $StepSeconds { $script:ui.FocusedEdit('Incoming port', '993') }
    Send-SpokeKeys '^a65536{ENTER}'
    Wait-Until 'an out-of-range port rejected without an encryption change' $StepSeconds {
        $script:ui.ShowsParts($text, 'Enter an incoming port from 1 to 65535.') -and
        $script:ui.FocusedEdit('Incoming port', '65536') -and $script:ui.Absent($button, 'Use STARTTLS for incoming mail')
    }
    Send-SpokeKeys '993'
    Wait-Until 'the corrected port and unchanged servers' $StepSeconds {
        $script:ui.FocusedEdit('Incoming port', '993') -and $script:ui.HiddenParts($text, 'Enter an incoming port') -and
        $script:ui.PreviewHolds('Incoming server', 'imap.web.de') -and $script:ui.PreviewHolds('Outgoing port', '587')
    }
    Wait-Until 'a port that does not match STARTTLS' $StepSeconds { $script:ui.MismatchSetupPort() }
    Wait-Until 'validation before any password prompt' $StepSeconds { $script:ui.Press('Continue') }
    Wait-Until 'the port error in view with the server editor still open' $StepSeconds {
        $script:ui.ShowsParts($text, 'Outgoing port 465 needs TLS', '587') -and $script:ui.FocusedEdit('Outgoing port', '465') -and
        $script:ui.Shows($button, 'Use TLS for outgoing mail') -and $script:ui.Shows($button, 'Continue')
    }
    Save-Screenshot 'server-port-error'
    Wait-Until 'the usual STARTTLS port' $StepSeconds { $script:ui.RestoreSetupPort() }
    Wait-Until 'the port correction to clear the warning' $StepSeconds {
        $script:ui.HiddenParts($text, 'Outgoing port 465 needs TLS')
    }
    Wait-Until 'port 465 with STARTTLS again' $StepSeconds { $script:ui.MismatchSetupPort() }
    Wait-Until 'validation of port 465' $StepSeconds { $script:ui.Press('Continue') }
    Wait-Until 'the explicit switch to TLS' $StepSeconds { $script:ui.Press('Use TLS for outgoing mail') }
    Wait-Until 'TLS to clear the warning and keep port 465' $StepSeconds {
        $script:ui.HiddenParts($text, 'Outgoing port 465 needs TLS') -and $script:ui.PreviewHolds('Outgoing port', '465')
    }
    Wait-Until 'separate user names and a custom SMTP port' $StepSeconds { $script:ui.EditSetupServers() }
    Wait-Until 'Continue after the server changes' $StepSeconds { $script:ui.Press('Continue') }
    Wait-Until 'the edited destinations with no password' $StepSeconds {
        $script:ui.ShowsParts($text, 'imap.web.de', '993', 'IMAP') -and
        $script:ui.ShowsParts($text, 'smtp.web.de', '2525', 'SMTP, TLS') -and
        $script:ui.ShowsParts($text, 'User name', 'sample-in') -and $script:ui.ShowsParts($text, 'User name', 'sample-out') -and
        $script:ui.Disabled('Connect') -and $script:ui.EditBeforePassword()
    }
    Wait-Until 'separate incoming and outgoing sign-in' $StepSeconds { $script:ui.ChooseSeparatePasswords() }
    Wait-Until 'editing with both password fields empty' $StepSeconds {
        $script:ui.Shows([SpokeTestWindow]::Edit, 'Outgoing app password') -and
        $script:ui.Disabled('Connect') -and $script:ui.Press('Edit servers')
    }
    Wait-Until 'the custom port to survive another edit' $StepSeconds {
        $script:ui.PreviewHolds('Outgoing port', '2525') -and $script:ui.Press('Continue')
    }
    Wait-Until 'review to remember both password fields and focus the first' $StepSeconds {
        $script:ui.ShowsParts($text, 'smtp.web.de', '2525', 'SMTP, TLS') -and
        $script:ui.Disabled('Connect') -and $script:ui.EditBeforePassword($true) -and $script:ui.Press('Back')
    }
    Wait-AddressAfterReview 'sample@web.de'
    Wait-Until 'Continue after Back with the same address' $StepSeconds { $script:ui.Press('Continue') }
    Wait-Until 'the same servers and two empty password fields after Back' $StepSeconds {
        $script:ui.ShowsParts($text, 'smtp.web.de', '2525', 'SMTP, TLS') -and
        $script:ui.ShowsParts($text, 'User name', 'sample-out') -and
        $script:ui.Disabled('Connect') -and $script:ui.EditBeforePassword($true) -and $script:ui.Press('Back')
    }
    Wait-AddressAfterReview 'sample@web.de'
    Send-SpokeKeys '^aother@web.de{ENTER}'
    Wait-Until 'a different address starts with its own defaults' $StepSeconds {
        $script:ui.ShowsParts($text, 'smtp.web.de', '587', 'STARTTLS') -and
        $script:ui.ShowsParts($text, 'User name for both servers', 'other@web.de') -and
        $script:ui.Disabled('Connect') -and $script:ui.EditBeforePassword() -and $script:ui.Press('Back')
    }
    Wait-AddressAfterReview 'other@web.de'
    Write-Output 'Passed: Back kept the password choice and server edits only for the same address.'
}

# ---- Run

$work = Join-Path $env:RUNNER_TEMP ('spoke-ui-' + [guid]::NewGuid().ToString('N').Substring(0, 12))
try {
    [IO.Compression.ZipFile]::ExtractToDirectory($Archive, $work)

    # Earlier versions opened fictional mail this way. The package must not open connected mail in its place.
    Start-Spoke -Arguments '--sample'
    if (-not $script:app.WaitForExit($StartSeconds * 1000)) { throw 'The packaged app stayed open when started with --sample.' }
    if ($script:app.ExitCode -ne 2) { throw "The packaged app ended with exit code $($script:app.ExitCode) when started with --sample." }
    if (Test-Path -LiteralPath $storage) { throw 'The packaged app wrote to its storage when started with --sample.' }
    Write-Output 'Passed: the packaged app refuses --sample and opens nothing.'

    if ($Direct) { Start-Spoke -Shortcut $startLink } else { Start-Spoke }
    Test-FirstUse 'Decline and exit'
    Start-Spoke
    Test-FirstUse 'Accept'
    Wait-Until 'the sign-in page' $StartSeconds {
        $script:ui.Shows($text, 'Spoke') -and $script:ui.FocusedEdit('Email address', '') -and
            $script:ui.Absent($button, 'Try sample inbox') -and
            $script:ui.Absent($link, 'Privacy') -and $script:ui.Absent($link, 'Support')
    }
    Save-Screenshot 'first-connect'
    Write-Output 'Passed: the sign-in page is on screen and offers no sample mail.'
    Test-ServerReview
    if ($Direct) { Test-SetupWhileOpen }
    Stop-Spoke
    Write-Output 'Passed: Spoke closes from the first-connect page with exit code 0.'

    if ($Direct) {
        foreach ($path in $startLink, $desktopLink) {
            Start-Spoke -Shortcut $path
            Assert-InstalledSignIn
            if ($path -eq $startLink) {
                Test-ServerReview
                Test-SetupWhileOpen
            }
            Stop-Spoke
        }
        Write-Output 'Passed: the portable app and both installed shortcuts opened and closed without connecting.'
        if ($CheckReopen) { Test-SetupReopen }
        return
    }

    Start-Spoke
    Wait-Until 'sign-in without a second terms review' $StartSeconds {
        $script:ui.FocusedEdit('Email address', '') -and $script:ui.Absent($button, 'Accept')
    }
    Stop-Spoke
    Start-Spoke -Sample
    Assert-SampleInbox $StartSeconds
    $script:ui.Maximize()
    Wait-Until 'the uncluttered inbox with the shortcut bar off' $StepSeconds { $script:ui.Absent($button, 'Hide keyboard shortcuts') }
    Wait-Until 'the command palette outside the overflow menu' $StepSeconds {
        $script:ui.Shows($button, 'Commands and shortcuts')
    }
    Wait-Until 'the combined account scope' $StepSeconds {
        (Test-CombinedScope)
    }
    Wait-Until 'the focused work quote to be the keyboard target' $StepSeconds {
        $script:ui.RowSelected($quote) -and $script:ui.FocusedQuote($false, $quote)
    }
    Test-InboxSidebars
    Write-Output 'Passed: Ctrl+B and Ctrl+period toggle the sidebars, J and K show mailbox-specific history and All accounts restores the work quote.'
    Test-LoadedSelection
    Send-SpokeKeys '^k' -OnRow $quote
    Send-SpokeKeys 'show shortcut bar' -InPalette
    Wait-Until 'Show shortcut bar in the palette' $StepSeconds {
        $script:ui.RowSelected([string[]] @('Show shortcut bar'))
    }
    Send-SpokeKeys '{ENTER}' -InPalette
    Wait-Until 'inbox keyboard shortcuts' $StepSeconds { $script:ui.Shows($button, 'Hide keyboard shortcuts') }
    Test-SearchAndReturn
    Wait-Until 'the list shortcut guide after closing search' $StepSeconds { Test-DoneShortcut $true }
    Wait-Until 'the control to hide the shortcuts' $StepSeconds { $script:ui.Press('Hide keyboard shortcuts') }
    Wait-Until 'the list to reclaim the shortcut row' $StepSeconds { $script:ui.Absent($button, 'Hide keyboard shortcuts') }
    Write-Output 'Passed: typing filters the inbox, Enter focuses the result and Esc returns focus to the inbox.'

    Open-Quote
    Save-Screenshot 'quote'
    Wait-Until 'the preview button' $StepSeconds { $script:ui.Press('Preview print-quote.txt') }
    Wait-Until 'the attachment text with the corrected price' $StepSeconds {
        $script:ui.PreviewHolds('Text of print-quote.txt', ('400 copies ' + [char]0x2014 + ' USD 650'))
    }
    Save-Screenshot 'preview'
    Wait-Until 'Close preview' $StepSeconds { $script:ui.Press('Close preview') }
    Wait-Until 'the preview to leave' $StepSeconds { $script:ui.Absent($button, 'Close preview') }
    Write-Output 'Passed: the work quote opens in the reader.'

    Open-Reply
    Write-Output 'Passed: Reply opens a message from the work address to Maya.'
    Test-ScheduleButton
    Write-Output 'Passed: Schedule sending opens beside Send, and Cancel returns to the reply without a time.'
    Test-ReplySources
    Write-Output 'Passed: the conversation opens straight from the reply with both quotes, Ctrl+Shift+O opens the original and Esc returns to the work reply.'
    Close-Reply
    Write-Output 'Passed: the untouched reply closes and the quote is back.'
    Test-OneClickDone
    Test-OneClickDone -Keyboard
    Test-OneClickDone -Reader
    Write-Output 'Passed: the row checkmark, keyboard Enter and reader Done archive only the Work quote, and Undo restores it.'
    Test-DoubleClickDone
    # Test the empty undo stack before Move to Inbox adds its own reversible steps.
    Test-ArchiveAndUndo
    Write-Output 'Passed: E Z restores and selects the work quote.'
    Test-RapidArchiveAndUndo
    Write-Output 'Passed: E E Z restores only the personal message with a fresh Undo action, then Z restores and selects the work quote.'
    Test-ReadingPane
    Write-Output 'Passed: P opens and closes the reading pane without losing focus on the restored Work row.'
    Test-LinkReview
    Write-Output 'Passed: both layout addresses can be reviewed and cancelled without leaving the message.'
    Test-EarlierSearchResult
    Write-Output 'Passed: searching 800 opens the first estimate and Reply answers the corrected USD 650 quote.'
    Test-OpenContactConversation
    Write-Output 'Passed: Open conversation left the search for the exact Work message, Reply answered it and Back selected it.'

    Stop-Spoke
    Write-Output 'Passed: Spoke closes by itself with exit code 0.'

    # Close at the first visible window, without waiting for the store or inbox.
    Start-Spoke -Sample
    Stop-Spoke
    Write-Output 'Passed: closing the sample window on launch returns exit code 0.'

    Start-Spoke -Sample
    Assert-SampleInbox $StartSeconds
    Wait-Until 'the shortcut preference to survive restart' $StepSeconds { $script:ui.Absent($button, 'Hide keyboard shortcuts') }
    Open-Quote
    Save-Screenshot 'reopened'
    Write-Output 'Passed: after a restart, Spoke returns to the sample inbox and opens the quote again.'
    Test-DoneRestore
    Test-DoneRestore -Keyboard
    Test-DoneRestore -Reader
    Write-Output 'Passed: Done rows offer Move to Inbox through pointer and keyboard, and the Done reader restores through the same action.'
    Open-Reply -Keyboard
    Write-Output 'Passed: Tab reaches the first estimate, Space opens and closes it, and R focuses a work reply to Maya.'
    Wait-Until 'Ctrl+Shift+B in the reply body' $StepSeconds { $script:ui.CopyShortcut($true, 'Message') }
    Wait-Until 'empty Cc and Bcc fields with focus in Bcc' $StepSeconds { $script:ui.CopyFieldsReady('Bcc') }
    Wait-Until 'Ctrl+Shift+C in Bcc' $StepSeconds { $script:ui.CopyShortcut($false, 'Bcc') }
    Wait-Until 'focus in Cc after Ctrl+Shift+C' $StepSeconds { $script:ui.CopyFieldsReady('Cc') }
    Close-Reply
    Open-Reply -SkipPicture
    Wait-Until 'Ctrl+Shift+C in the reply body' $StepSeconds { $script:ui.CopyShortcut($false, 'Message') }
    Wait-Until 'empty Cc and Bcc fields with focus in Cc from the keyboard' $StepSeconds { $script:ui.CopyFieldsReady() }
    Write-Output 'Passed: Ctrl+Shift+B and Ctrl+Shift+C reveal and focus Bcc and Cc in a reply.'
    Close-Reply
    Open-Reply -SkipPicture
    Wait-Until 'the copy fields button' $StepSeconds { $script:ui.Press('Add Cc and Bcc') }
    Wait-Until 'empty Cc and Bcc fields with focus in Cc' $StepSeconds { $script:ui.CopyFieldsReady() }
    Write-Output 'Passed: the To row reveals Cc and Bcc and focuses Cc.'
    Close-Reply
    Test-OpenConversationDraft
    Write-Output 'Passed: Open draft restores the edited subject, body and Work identity before and after restart.'
    Test-FollowUps
    Write-Output 'Passed: Ctrl+K finds Follow-ups by the reminders alias, Stop reminder removes only the Work reminder and Z restores it.'
    Stop-Spoke
} catch {
    if ($script:app -and -not $script:app.HasExited) { Save-Screenshot 'failure' }
    throw
} finally {
    # Only the process started here. Problems in this part must not hide the result above.
    try {
        if ($script:app -and -not $script:app.HasExited) {
            $script:app.Kill()
            [void]$script:app.WaitForExit(10000)
        }
    } catch { Write-Warning "Could not end the Spoke process of this test. $($_.Exception.Message)" }
    for ($i = 1; $i -le 10 -and (Test-Path -LiteralPath $work); $i++) {
        try { Remove-Item -LiteralPath $work -Recurse -Force }
        catch {
            if ($i -eq 10) { Write-Warning 'Could not remove the extracted app.' }
            else { Start-Sleep -Milliseconds 500 }
        }
    }
}
if ($KeepFixture) {
    # This directory was absent before the walkthrough. Keep it on the same volume.
    [IO.Directory]::Move($storage, "$storage.test-$([guid]::NewGuid().ToString('N'))")
}
Write-Output 'Spoke desktop test passed. The sample store stays in the local app data of this runner.'
