# Measures the real Windows app on 50,000 synthetic messages. docs/windows-benchmark.md says what the numbers mean.
[CmdletBinding(PositionalBinding = $false)]
param(
    # run builds, measures and reports. build and compile stop earlier. report reads old receipts, check tests this script.
    # prepare-cold and cold measure the first start after Windows was restarted.
    [Parameter(Position = 0)] [ValidateSet('run', 'build', 'compile', 'report', 'check', 'prepare-cold', 'cold')] [string] $Command = 'run',
    # For report: receipts, or folders with receipts.
    [Parameter(ValueFromRemainingArguments)] [string[]] $Receipts = @(),
    # 800 messages and five rounds. Shows whether the steps work and measures nothing useful.
    [switch] $Smoke,
    # Profile the full workload at 960 DIPs on a small display. Cannot qualify a release.
    [switch] $CompactProfile,
    # Launches of each kind, idle and during a sync. A result needs five.
    [ValidateRange(1, 50)] [int] $Launches = 5,
    # The app from an earlier build, also from another computer. Without it the app is built first.
    [string] $App,
    # Fail unless every target is met.
    [switch] $RequireTargets,
    # A new file with every single attempt.
    [string] $Csv
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$source = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$work = Join-Path $source 'target/windows-benchmark'
$coldPlan = Join-Path $work 'cold.json'
# The app builds the same path from a name and accepts nothing else, so it never opens a store with real mail.
$stores = Join-Path ([IO.Path]::GetTempPath()) 'SpokeBenchmark'
$size = $Smoke ? 'smoke' : 'full'
if ($CompactProfile -and ($Smoke -or $RequireTargets -or $Command -notin 'run', 'report')) {
    throw 'Use -CompactProfile only on run or report, without -Smoke or -RequireTargets.'
}

$threads = 'typical', 'single', 'medium', 'long', 'longest'
$searches = 'rare', 'common', 'subject', 'filter', 'unique', 'topic'
$phases = 'received', 'before', 'queue', 'encode', 'engine', 'bridge', 'decode', 'between', 'apply', 'screen'

# ---- Build

function Invoke-Tool([string] $Name, [string[]] $Arguments) {
    & $Name @Arguments | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$Name failed with exit code $LASTEXITCODE." }
}

function Get-Digest([string] $Text) {
    [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($Text))).ToLowerInvariant()
}

# The same digest as in the Apple app. It covers the code that generates and stores the mail.
function Get-Fixture {
    Get-Digest (-join $('mail-fixture/src/lib.rs', 'core/src/benchmark.rs', 'store/src/schema.sql', 'store/src/mail.rs' | ForEach-Object {
        "$(Get-Digest ([IO.File]::ReadAllText((Join-Path $source "crates/$_")).Replace("`r`n", "`n")))  crates/$_`n"
    }))
}

function Get-Build([string] $Folder) {
    $files = [string[]] @(Get-ChildItem -LiteralPath $Folder -Recurse -File |
        ForEach-Object { [IO.Path]::GetRelativePath($Folder, $_.FullName).Replace('\', '/') })
    [Array]::Sort($files, [StringComparer]::Ordinal)
    Get-Digest (-join $($files | ForEach-Object { "$((Get-FileHash -LiteralPath (Join-Path $Folder $_)).Hash)  $_`n" }))
}

function Build-Engine {
    # Apart from the engine of the ordinary app, which must not know the commands of the benchmark.
    $target = Join-Path $source 'target/benchmark-rust'
    Push-Location $source
    try {
        if ($IsWindows) {
            & (Join-Path $PSScriptRoot 'build-engine.ps1') -Benchmark | Out-Host
        }
        else { Invoke-Tool env @('SPOKE_BENCHMARK=1', "CARGO_TARGET_DIR=$target", 'bash', 'scripts/build-rust.sh', 'windows') }
    }
    finally { Pop-Location }
    $library = Join-Path $target ($IsWindows ? 'x86_64-pc-windows-msvc/release/spoke.dll' : 'x86_64-pc-windows-gnu/release/spoke.dll')
    $text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($library))
    if (-not $text.Contains('benchmarkSeed') -or -not $text.Contains('spoke.v1.benchmark')) { throw "$library is not a benchmark engine." }
    $library
}

# A folder of its own for everything, and no client IDs, so this app cannot sign in anywhere.
function Invoke-Project([string] $Step, [string[]] $More) {
    Invoke-Tool dotnet (@($Step, (Join-Path $PSScriptRoot 'Desktop/Spoke.Desktop.csproj'), '-c', 'Release',
        '--artifacts-path', (Join-Path $work ($Step -eq 'publish' ? 'published' : 'artifacts')), '-p:SpokeBenchmark=true', "-p:SpokeFixture=$(Get-Fixture)",
        '-p:GoogleClientId=', '-p:MicrosoftClientId=') + $More)
}

function Build-App {
    $library = Build-Engine
    $folder = Join-Path $work 'app'
    if (Test-Path -LiteralPath $folder) { Remove-Item -LiteralPath $folder -Recurse -Force }
    Invoke-Project publish @('-r', 'win-x64', '--self-contained', 'true', '-o', $folder, "-p:SpokeLibrary=$library")
    $folder
}

function Test-Binding([string] $Binding) {
    if (-not (Test-Path -LiteralPath $Binding -PathType Leaf)) { throw "$Binding is missing." }
    # Run under the project's runtime. The host PowerShell can use an older .NET.
    $runner = Join-Path $PSScriptRoot 'BenchmarkChecks/Spoke.BenchmarkChecks.csproj'
    $out = Join-Path $work 'checks'
    Invoke-Tool dotnet @('build', $runner, '-c', 'Release', '--artifacts-path', $out, "-p:BenchmarkBinding=$Binding")
    Invoke-Tool dotnet @((Join-Path $out 'bin/Spoke.BenchmarkChecks/release/Spoke.BenchmarkChecks.dll'))
}

# ---- Launches

function Get-App {
    if (-not $IsWindows) { throw 'Only Windows can start the app. The commands build, compile, report and check work anywhere.' }
    if (-not $App) { return Build-App }
    if (-not (Test-Path -LiteralPath (Join-Path $App 'SpokeBenchmark.exe'))) { throw "$App has no SpokeBenchmark.exe." }
    (Resolve-Path -LiteralPath $App).Path
}

function Wait-Benchmark([Diagnostics.Process] $Child, [timespan] $Limit, [string] $Phase) {
    if ($Child.WaitForExit($Limit)) { return $Child.ExitCode }
    # A blocked UI thread can't run the app's own timeout handler.
    try { $Child.Kill($true) }
    catch [InvalidOperationException] { if (-not $Child.HasExited) { throw } }
    if (-not $Child.WaitForExit(10000)) { throw "Could not stop $Phase (PID $($Child.Id))." }
    throw [TimeoutException]::new("$Phase (PID $($Child.Id)) exceeded $Limit.")
}

function Invoke-App([string] $Folder, [string[]] $Arguments, [switch] $Timed, [switch] $Small) {
    $start = [Diagnostics.ProcessStartInfo]::new((Join-Path $Folder 'SpokeBenchmark.exe'))
    $start.UseShellExecute = $false
    # Runtime switches and profilers from this session would change what is measured.
    foreach ($name in @($start.Environment.Keys) -match '^(DOTNET|COMPlus|CORECLR)_') { [void] $start.Environment.Remove($name) }
    foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
    if ($Timed) { $start.ArgumentList.Add([Diagnostics.Stopwatch]::GetTimestamp().ToString()) }
    $child = [Diagnostics.Process]::Start($start)
    try {
        $phase = $Timed ? $Arguments[2] : 'seed'
        $limit = $Small ? [timespan]::FromMinutes(5) : [timespan]::FromHours(1)
        Write-Host "Running $phase (PID $($child.Id), limit $limit)."
        Wait-Benchmark $child $limit $phase
    }
    finally { $child.Dispose() }
}

function Initialize-Store([string] $Folder, [string] $Name, [string] $Size) {
    Write-Host 'Preparing the synthetic mailbox.'
    $code = Invoke-App $Folder @('seed', $Name, $Size) -Small:($Size -ceq 'smoke')
    if ($code -eq 0) { return }
    $reason = Join-Path $stores "$Name/failure.txt"
    throw "The mailbox was not prepared (exit code $code). $((Test-Path -LiteralPath $reason) ? (Get-Content -Raw -LiteralPath $reason) : '')"
}

# Keeps the receipt and the pictures, also of a launch that failed.
function Measure-Launch([string] $Folder, [string] $Name, [string] $Scenario, [string] $Size, [string] $Build, [string] $Receipt) {
    $store = Join-Path $stores $Name
    try {
        $code = Invoke-App $Folder @('run', $Name, $Scenario, $Size, $Build) -Timed -Small:($Size -ceq 'smoke')
    }
    finally {
        # The app writes the receipt before shutdown. Keep it even if shutdown hangs.
        if (Test-Path -LiteralPath "$store/receipt.json") {
            Copy-Item -LiteralPath "$store/receipt.json" -Destination $Receipt
            Write-Host "Saved $Scenario receipt to $Receipt."
        }
        if (Test-Path -LiteralPath "$store/fault.txt") {
            Copy-Item -LiteralPath "$store/fault.txt" -Destination ([IO.Path]::ChangeExtension($Receipt, 'fault.txt'))
        }
        if (Test-Path -LiteralPath "$store/pictures") {
            [IO.Compression.ZipFile]::CreateFromDirectory("$store/pictures", [IO.Path]::ChangeExtension($Receipt, 'zip'))
        }
    }
    if ($code -eq 0 -and (Test-Path -LiteralPath $Receipt)) { return }
    $reason = if (Test-Path -LiteralPath "$store/fault.txt") {
        Get-Content -Raw -LiteralPath "$store/fault.txt"
    } elseif (Test-Path -LiteralPath $Receipt) {
        (Get-Content -Raw -LiteralPath $Receipt | ConvertFrom-Json).failure
    } else { 'It left no receipt.' }
    throw "The launch failed (exit code $code). $reason"
}

function New-Output { (New-Item -ItemType Directory -Path (Join-Path $work "receipts/$(Get-Date -Format 'yyyyMMdd-HHmmss')")).FullName }

# ---- Receipts

function Assert-That([bool] $Holds, [string] $Reason) { if (-not $Holds) { throw $Reason } }

# What one launch does, in order. The same as in the Apple app.
function Get-Schedule([string] $Scenario, [bool] $Small) {
    '-100 start'
    if ($Scenario -ceq 'start') { return }
    $warm, $rounds = if ($Small) { 2, 3 } else { 10, 120 }
    for ($trial = -$warm; $trial -lt $rounds; $trial++) {
        $i = $trial -lt 0 ? $trial + $warm : $trial
        "$trial thread.$($threads[($i + 1) % 5])"
        "$trial search.$($searches[$i % ($Small ? 2 : 6)])"
        "$trial list.inbox"
        "$trial typed.update"
        if (-not $Small) { "$trial archive.paged"; "$trial undo.paged" }
        "$trial archive"
        "$trial undo"
    }
}

# The engine calls that a result cannot do without, in order.
function Get-Needed([string] $Name) {
    switch ($Name.Split('.')[0]) { 'thread' { 'thread' } 'archive' { 'mutate' } 'undo' { 'undo', 'list' } default { 'list' } }
}

# Times and sizes are whole numbers, and none is negative.
function Assert-Numbers([string] $Json) {
    $wrong = [regex]::Match($Json, '"(\w+(?:Ns|Bytes))"\s*:(?>\s*)(?!\d+\s*[,}])')
    if ($wrong.Success) { throw "$($wrong.Groups[1].Value) is not a time or a size." }
}

function Get-HostKey($At) {
    $At | Select-Object -Property * -ExcludeProperty uptimeSeconds, battery, saver, remote, debugger | ConvertTo-Json -Compress
}

function Assert-PageTiming($Timing, [long] $Window) {
    foreach ($field in 'prepareNs', 'transactionNs', 'walFrames', 'walCopied', 'automaticAt') {
        $property = $Timing.PSObject.Properties[$field]
        if (-not $property) { throw "Missing $field in pageTiming." }
        $value = $property.Value
        $counter = $field -notlike '*Ns'
        if ($counter -and $null -eq $value) { continue }
        if (($value -isnot [long] -and $value -isnot [int]) -or $value -lt 0 -or ($counter -and $value -gt [uint32]::MaxValue)) {
            throw "Invalid $field in pageTiming."
        }
    }
    if (($null -eq $Timing.walFrames) -ne ($null -eq $Timing.walCopied) -or $Timing.walCopied -gt $Timing.walFrames) {
        throw 'Inconsistent WAL frame counts in pageTiming.'
    }
    if ($Timing.prepareNs -gt $Window -or $Timing.transactionNs -gt $Window - $Timing.prepareNs) {
        throw 'Preparation and transaction exceed the page write interval.'
    }

    # Worker durations are independent of the page write interval.
    $m = $Timing.PSObject.Properties['maintenance']?.Value
    if ($null -eq $m) { return }
    $count = [bigint]::Zero
    foreach ($field in 'complete', 'partial', 'busy', 'failed', 'elapsedNs', 'maxNs') {
        $value = $m.PSObject.Properties[$field]?.Value
        if ($null -eq $value -or $value.GetType() -notin [int], [long], [uint64], [bigint] -or
            $value -lt 0 -or [bigint]$value -gt [bigint][uint64]::MaxValue) {
            throw "Invalid $field in pageTiming.maintenance."
        }
        if ($field -notlike '*Ns') { $count += [bigint]$value }
    }
    $short = $m.PSObject.Properties['shortTail']?.Value
    if ($null -ne $short -and ($short.GetType() -notin [int], [long], [uint64], [bigint] -or
            $short -lt 0 -or [bigint]$short -gt $count -or [bigint]$short -gt [bigint][uint64]::MaxValue)) {
        throw 'Invalid shortTail in pageTiming.maintenance.'
    }
    if ([bigint]$m.maxNs -gt [bigint]$m.elapsedNs -or [bigint]$m.elapsedNs -gt $count * [bigint]$m.maxNs) {
        throw 'Inconsistent maintenance durations.'
    }
}

# Old captures did not separate the three times the sync worker held the lock.
# Clockless engines send all zeroes. Do not substitute wall time in either case.
function Assert-LockTiming($Page, $Timing) {
    $shared = $Page.commitStartNs -gt 0
    $last = $shared ? $Page.startNs : 0L
    foreach ($field in 'lookupStartNs', 'lookupEndNs', 'writeStartNs', 'beforeCountStartNs', 'beforeCountEndNs',
             'commitStartNs', 'commitEndNs', 'afterCountStartNs', 'afterCountEndNs', 'writeEndNs', 'statusStartNs', 'statusEndNs') {
        $source = $field.StartsWith('commit') ? $Page : $Timing
        $value = $source.PSObject.Properties[$field]?.Value
        if (($value -isnot [long] -and $value -isnot [int]) -or $value -lt $last -or
            $value -gt $Page.endNs -or (-not $shared -and $value -ne 0)) {
            throw "Invalid $field in lockTiming."
        }
        $last = $value
    }
}

# When the engine wrote each page of older mail. Empty if its clock was not the one of the app.
function Get-Commits($Run) {
    $pages = @($Run.backfill)
    if ($Run.scenario -cne 'sync') {
        Assert-That ($pages.Count -eq 0) 'Older mail arrived in a launch without a sync.'
        return
    }
    Assert-That ($pages.Count -ge $Run.rounds) 'The sync brought too few pages.'
    $previous = $Run.openedNs
    $clocks = @($pages | Where-Object { $_.commitStartNs -gt 0 }).Count
    Assert-That ($clocks -in 0, $pages.Count) 'Only some pages say when they were written.'
    $timed = $null -ne $pages[0].PSObject.Properties['pageTiming']?.Value
    $locks = $null -ne $pages[0].PSObject.Properties['lockTiming']?.Value
    for ($i = 0; $i -lt $pages.Count; $i++) {
        $page = $pages[$i]
        if ($page.accountId -cne ('work', 'personal')[$i % 2] -or $page.messages -ne 12 -or $page.next -ne 25000 + 12 * (1 + ($i -shr 1)) -or
            $page.debugAssertions -ne $false) { throw "Page $($i + 1) of the sync is not the expected one." }
        if ($previous -gt $page.startNs -or $page.startNs -ge $page.endNs -or $page.waitNs + $page.holdNs -gt $page.endNs - $page.startNs) {
            throw "The times of page $($i + 1) contradict each other."
        }
        $previous = $page.endNs
        $timing = $page.PSObject.Properties['pageTiming']?.Value
        Assert-That ($timed -eq ($null -ne $timing)) 'Only some pages have pageTiming.'
        if ($timed) {
            $window = $clocks ? ($page.commitEndNs - $page.commitStartNs) : ($page.endNs - $page.startNs)
            Assert-PageTiming $timing $window
        }
        $phases = $page.PSObject.Properties['lockTiming']?.Value
        Assert-That ($locks -eq ($null -ne $phases)) 'Only some pages have lockTiming.'
        if ($locks) { Assert-LockTiming $page $phases }
        if ($clocks -eq 0) { continue }
        if ($page.startNs -gt $page.commitStartNs -or $page.commitStartNs -ge $page.commitEndNs -or $page.commitEndNs -gt $page.endNs) {
            throw "Page $($i + 1) was written outside its call."
        }
        , ($page.commitStartNs, $page.commitEndNs)
    }
}

# Checks one attempt and splits its time. Each part ends where the next one starts, so together they are the time until it was visible.
function Split-Sample($Sample, [int] $Schema) {
    $name, $start, $received, $drawn = $Sample.name, $Sample.startNs, $Sample.receivedNs, $Sample.drawnNs
    if ($start -le 0 -or $start -gt $received -or $received -gt $drawn -or $drawn -gt $Sample.hiddenNs -or
        $Sample.hiddenNs -ge $Sample.visibleNs -or $Sample.visibleNs -gt $Sample.settledNs) { throw "The times of $name contradict each other." }
    if ($Sample.copies -lt 2 -or $Sample.ink -lt 64 -or $Sample.alike -lt 0 -or $Sample.alike -gt 0.5) { throw "There is no picture of $name." }
    $calls = @($Sample.calls)
    $made = foreach ($call in $calls) { $call.op }
    if ("$made" -cne "$(Get-Needed $name)") { throw "$name lacks the engine calls it needs." }

    # Only a restored Undo can show a row before the engine supplies it.
    # The later page must come from a read made after the write finished.
    $preview = $false
    if ($Schema -ge 4) {
        foreach ($stamp in 'restoredNs', 'confirmedNs') {
            if (-not $Sample.PSObject.Properties[$stamp] -or
                ($Sample.$stamp -isnot [long] -and $Sample.$stamp -isnot [int]) -or $Sample.$stamp -lt 0) {
                throw "Invalid $stamp for $name."
            }
        }
        $preview = $Sample.restoredNs -gt 0
        if ($preview) {
            if ($name -cnotin 'undo', 'undo.paged' -or $Sample.restoredNs -lt $received -or $Sample.restoredNs -gt $drawn -or
                $Sample.returned -ne $false -or $calls[0].issuedNs -lt $received -or $calls[1].issuedNs -lt $calls[0].decodedNs -or
                $Sample.confirmedNs -lt $Sample.settledNs -or $Sample.confirmedNs -lt $calls[1].decodedNs) {
                throw "The restoration of $name was not confirmed."
            }
        }
        elseif ($Sample.confirmedNs -ne 0) { throw "Unexpected confirmation for $name." }
    }

    # The parts in order, each with the moment it ends.
    $ends = [Collections.Generic.List[object]]::new()
    $ends.AddRange([object[]] ('received', $received))
    foreach ($call in $calls) {
        $issued, $encoded, $returned, $decoded = $call.issuedNs, $call.encodedNs, $call.returnedNs, $call.decodedNs
        if ($issued -gt $call.startedNs -or $call.startedNs -gt $encoded -or $encoded -gt $returned -or $returned -gt $decoded -or
            $call.engineNs -le 0 -or $call.engineNs -gt $returned - $encoded) { throw "The times of a call in $name contradict each other." }
        if ($call.op -ceq 'list') {
            if ($call.limit -ne ($name.EndsWith('.paged') ? 200 : 50)) { throw "$name loaded a page of another size." }
            # A reload that the sync asked for can already be waiting and bring a row back. It then counts from the input on.
            if ($decoded -lt $start) { throw "A call in $name is older than its input." }
        }
        elseif ($issued -lt $start) { throw "A call in $name is older than its input." }
        # The list can change from memory while a write is pending.
        if ($call.op -ceq 'mutate' -or $preview) { continue }
        if ($decoded -gt $drawn) { throw "$name was drawn before its data arrived." }
        $ends.AddRange([object[]] (($ends.Count -eq 2 ? 'before' : 'between'), $issued, 'queue', $call.startedNs, 'encode', $encoded,
            'engine', ($encoded + $call.engineNs), 'bridge', $returned, 'decode', $decoded))
    }
    $ends.AddRange([object[]] ('apply', $drawn, 'screen', $Sample.visibleNs))
    $parts = @{}
    foreach ($phase in $phases) { $parts[$phase] = 0L }
    $cursor = $start
    for ($i = 0; $i -lt $ends.Count; $i += 2) {
        $end = $ends[$i + 1]
        if ($end -le $cursor) { continue }
        $parts[$ends[$i]] += $end - $cursor
        $cursor = $end
    }
    if ($cursor -ne $Sample.visibleNs) { throw "The parts of $name do not add up." }
    $parts
}

# The first copy follows the UI check. Every retry waits for DwmFlush.
# The match index is one-based and excludes the picture taken before input.
function Assert-Observer($Sample) {
    $name = $Sample.name
    foreach ($field in 'startNs', 'receivedNs', 'drawnNs', 'readyNs', 'firstCopyStartNs', 'firstCopyEndNs',
        'hiddenNs', 'hiddenEndNs', 'visibleStartNs', 'visibleNs', 'settledNs', 'finalCopyStartNs', 'finalCopyEndNs',
        'copies', 'firstMatchIndex', 'dwmFlushNs') {
        $property = $Sample.PSObject.Properties[$field]
        if (-not $property -or ($property.Value -isnot [long] -and $property.Value -isnot [int]) -or $property.Value -lt 0) {
            throw "Invalid $field for $name."
        }
    }
    $index, $begin, $end = $Sample.firstMatchIndex, $Sample.firstCopyStartNs, $Sample.firstCopyEndNs
    if ($Sample.drawnNs -gt $Sample.readyNs -or $Sample.readyNs -gt $begin -or $begin -ge $end -or
        $index -lt 1 -or $index -ge $Sample.copies -or $Sample.copies -gt [int]::MaxValue -or
        ($Sample.settledNs -gt $Sample.visibleNs -and $index -eq $Sample.copies - 1)) {
        throw "Invalid first copy or match index for $name."
    }
    if ($index -eq 1) {
        if ($Sample.hiddenEndNs -ne 0 -or $begin -ne $Sample.visibleStartNs -or $end -ne $Sample.visibleNs -or $Sample.dwmFlushNs -ne 0) {
            throw "Invalid first-copy hit for $name."
        }
    }
    else {
        # With one miss the first and last miss must be the same copy.
        # With several, exclude the last miss itself from the possible wait.
        $available = $Sample.visibleStartNs - $Sample.hiddenEndNs
        if ($index -eq 2) {
            if ($begin -ne $Sample.hiddenNs -or $end -ne $Sample.hiddenEndNs) { throw "Invalid single miss for $name." }
        }
        else {
            # Each unrecorded intermediate copy took at least one nanosecond.
            $earlier = $Sample.hiddenNs - $end - ($index - 3)
            if ($earlier -lt 0 -or $Sample.hiddenEndNs -eq 0) { throw "Invalid earlier copies for $name." }
            $available += $earlier
        }
        if ($Sample.dwmFlushNs -gt $available) {
            throw "Invalid DwmFlush time for $name."
        }
    }
    if ($Sample.finalCopyStartNs - $Sample.settledNs -lt 150000000L -or $Sample.finalCopyEndNs -le $Sample.finalCopyStartNs -or
        ($Sample.restoredNs -gt 0 -and $Sample.confirmedNs -lt $Sample.finalCopyEndNs)) {
        throw "Invalid quiet interval or confirmation for $name."
    }
}

# The copies of the screen around the result: the last one without it, the first one with it, and the time between them.
# If the first copy shows it, none was seen without it. HiddenNs then repeats the frame, which is no such evidence, so hidden stays empty.
function Get-Copies($Sample, [int] $Schema) {
    $missed = $Sample.hiddenNs -gt $Sample.drawnNs
    $copies = @{ capture = $null; missCapture = $null; gap = $null }
    if ($Schema -ge 3) {
        $name = $Sample.name
        foreach ($field in 'hiddenEndNs', 'visibleStartNs') {
            if (-not $Sample.PSObject.Properties[$field]) { throw "The copies of $name lack $field." }
        }
        $last, $first = $Sample.hiddenEndNs, $Sample.visibleStartNs
        $missed = $last -ne 0
        if ($first -lt $Sample.drawnNs -or $first -ge $Sample.visibleNs -or
            ($missed ? ($last -le $Sample.hiddenNs -or $last -gt $first) : ($Sample.hiddenNs -ne $Sample.drawnNs))) {
            throw "The copies of $name contradict each other."
        }
        $copies.capture = $Sample.visibleNs - $first
        if ($missed) { $copies.missCapture, $copies.gap = ($last - $Sample.hiddenNs), ($first - $last) }
    }
    $copies.hidden = $missed ? $Sample.hiddenNs - $Sample.startNs : $null
    $copies
}

# Intersections with the native call, not an assertion about lock ownership
# at each instant of that call. Count and commit are subsets of the write.
function Get-LockOverlap($Calls, $Pages, [int] $First) {
    $overlap = [ordered]@{ lookup = 0L; write = 0L; countBefore = 0L; commit = 0L; countAfter = 0L; status = 0L }
    foreach ($call in $Calls) {
        $a = [long] $call.encodedNs
        $b = [long] $call.returnedNs
        for ($i = $First; $i -lt $Pages.Count -and $Pages[$i].startNs -lt $b; $i++) {
            $p = $Pages[$i]
            if ($p.endNs -le $a) { continue }
            $t = $p.lockTiming
            foreach ($span in @(
                ('lookup', $t.lookupStartNs, $t.lookupEndNs),
                ('write', $t.writeStartNs, $t.writeEndNs),
                ('countBefore', $t.beforeCountStartNs, $t.beforeCountEndNs),
                ('commit', $p.commitStartNs, $p.commitEndNs),
                ('countAfter', $t.afterCountStartNs, $t.afterCountEndNs),
                ('status', $t.statusStartNs, $t.statusEndNs)
            )) {
                $duration = [Math]::Min($b, [long]$span[2]) - [Math]::Max($a, [long]$span[1])
                if ($duration -gt 0) { $overlap[$span[0]] += $duration }
            }
        }
    }
    $overlap
}

# Refuses a receipt that is incomplete, contradicts itself or comes from another kind of build. Returns its attempts.
function Test-Receipt($Run, [bool] $Small, [string] $Launch = '', [switch] $Compact) {
    Assert-That (($Run.schema -is [int] -or $Run.schema -is [long]) -and $Run.schema -in 1, 2, 3, 4, 5, 6, 7 -and
        $Run.platform -ceq 'Windows' -and $Run.endpoint -ceq 'screenCopy') 'It is no receipt of this benchmark.'
    Assert-That ($null -eq $Run.failure) "The launch failed. $($Run.failure)"
    Assert-That ($Run.scenario -cin 'idle', 'sync', 'start') 'The scenario is unknown.'
    Assert-That ($Run.smoke -eq $Small) ($Small ? 'It is not a smoke run.' : 'It is a smoke run. Read it with -Smoke.')
    $warm, $rounds, $messages = if ($Small) { 2, 3, 800 } else { 10, 120, 50000 }
    Assert-That ($Run.warmups -eq $warm -and $Run.rounds -eq $rounds -and $Run.messages -eq $messages) 'The workload is another one.'
    Assert-That ($Run.managedDebug -eq $false) 'The app was built for debugging.'
    foreach ($digest in $Run.build, $Run.fixture) { Assert-That ($digest -cmatch '\A[0-9a-f]{64}\z') 'It does not say what was measured.' }
    $at = $Run.startHost
    Assert-That ((Get-HostKey $at) -ceq (Get-HostKey $Run.endHost)) 'The computer or the window changed during the launch.'
    $narrow = [Math]::Abs($at.width - 960) -le 1
    $standard = $Compact ? ($narrow -and -not $Small) : ([Math]::Abs($at.width - 1100) -le 1 -or ($Small -and $narrow))
    if ($Run.schema -ge 6) {
        # Measure the shipping layout. Both sizes show the mailbox sidebar.
        # At 960 the right pane folds away, leaving 772 units for the list.
        $expected = $narrow ? 772 : 667
        $standard = $standard -and $at.textScale -eq 1 -and $at.layout -ceq 'PreviewBelow' -and
            $at.singleLine -is [bool] -and -not $at.singleLine -and $at.mailboxes -is [bool] -and $at.mailboxes -and
            $at.contact -is [bool] -and $at.contact -eq (-not $narrow) -and $at.overlay -is [bool] -and -not $at.overlay -and
            $at.listWidth -is [ValueType] -and [Math]::Abs([double]$at.listWidth - $expected) -le 3
    } else {
        $standard = $standard -and $at.singleLine
    }
    Assert-That ($standard -and -not $at.readingPane) 'The window did not have the standard layout.'
    $moments = $Run.scenario -ceq 'start' ? 'start end' : 'start warm end'
    Assert-That (($Run.memory.ForEach({ $_.at }) -join ' ') -ceq $moments) 'Memory was not recorded.'

    $schedule = @(Get-Schedule $Run.scenario $Small)
    Assert-That (@($Run.samples).Count -eq $schedule.Count) "It has $(@($Run.samples).Count) of $($schedule.Count) attempts."
    $first = $Run.samples[0]
    Assert-That ($first.startNs -eq $Run.requestedNs -and $first.receivedNs -eq $Run.enteredNs -and $Run.enteredNs -le $Run.windowNs -and
        $Run.windowNs -le $Run.loadedNs -and $Run.loadedNs -le $Run.openedNs -and
        $Run.openedNs -le $first.drawnNs) 'The times of the start contradict each other.'
    $commits = @(Get-Commits $Run)
    $clock = $commits.Count -gt 0
    $lockClock = $clock -and $null -ne $Run.backfill[0].PSObject.Properties['lockTiming']?.Value
    $pageIndex = 0
    $previous = $next = 0
    for ($n = 0; $n -lt $schedule.Count; $n++) {
        $sample = $Run.samples[$n]
        if ($sample.serial -ne $n + 1 -or "$($sample.trial) $($sample.name)" -cne $schedule[$n]) { throw "Attempt $($n + 1) is not the expected one." }
        if ($sample.startNs -lt $previous) { throw "Attempt $($n + 1) began before the one before it was over." }
        $parts = Split-Sample $sample $Run.schema
        $preview = $Run.schema -ge 4 -and $sample.restoredNs -gt 0
        $previous = $preview ? $sample.confirmedNs : $sample.settledNs
        $copies = Get-Copies $sample $Run.schema
        if ($Run.schema -ge 5) {
            Assert-Observer $sample
            if (-not $preview) { $previous = $sample.finalCopyEndNs }
        }
        # Keep command durations separate from visible phases. A write can
        # finish after the screen changes, and Undo needs two calls.
        $lockWait = $active = $null
        if ($Run.schema -ge 2) {
            $lockWait = $active = 0L
            foreach ($call in $sample.calls) {
                if (-not $call.PSObject.Properties['commandWaitNs'] -or $null -eq $call.commandWaitNs -or
                    $call.commandWaitNs -lt 0 -or $call.commandWaitNs -gt $call.engineNs) {
                    throw "Invalid lock wait for $($sample.name)."
                }
                $lockWait += $call.commandWaitNs
                $active += $call.engineNs - $call.commandWaitNs
            }
        }
        $changes = $sample.name -cmatch '^(archive|undo)'
        $stored = $changes ? $sample.calls[0].decodedNs - $sample.startNs : $null
        # How long the engine was writing a page while the app waited for it.
        $end = ($preview -or $sample.name -clike 'archive*') ? $sample.calls[0].decodedNs : $sample.drawnNs
        $met = 0L
        while ($next -lt $commits.Count -and $commits[$next][1] -le $sample.startNs) { $next++ }
        for ($c = $next; $c -lt $commits.Count -and $commits[$c][0] -lt $end; $c++) {
            $met += [Math]::Min($end, $commits[$c][1]) - [Math]::Max($sample.startNs, $commits[$c][0])
        }
        $row = [ordered]@{
            launch = $Launch; load = $Run.scenario; serial = $sample.serial; trial = $sample.trial; name = $sample.name; target = $sample.target
            visible = $sample.visibleNs - $sample.startNs; hidden = $copies.hidden; settled = $sample.settledNs - $sample.startNs
            restored = $preview ? $sample.restoredNs - $sample.startNs : $null
            confirmed = $preview ? $sample.confirmedNs - $sample.startNs : $null
            stored = $stored; returned = $sample.returned; writing = $clock ? $met : $null
        }
        foreach ($phase in $phases) { $row[$phase] = $parts[$phase] }
        # Subdivide the existing apply time without changing its meaning on older receipts.
        foreach ($field in 'afterDecode', 'prepareBody', 'returnToUi', 'render') { $row[$field] = $null }
        if ($Run.schema -ge 7 -and $sample.name -clike 'thread.*') {
            $call = $sample.calls[0]
            $reader = $call.PSObject.Properties['reader']?.Value
            foreach ($tick in 'startedNs', 'preparedNs', 'applyingNs') {
                if ($null -eq $reader -or -not $reader.PSObject.Properties[$tick] -or
                    ($reader.$tick -isnot [long] -and $reader.$tick -isnot [int])) { throw "Missing reader time $tick." }
            }
            if ($reader.startedNs -lt $call.decodedNs -or $reader.preparedNs -lt $reader.startedNs -or
                $reader.applyingNs -lt $reader.preparedNs -or $sample.drawnNs -lt $reader.applyingNs) {
                throw "Invalid reader times for $($sample.name)."
            }
            $row['afterDecode'] = $reader.startedNs - $call.decodedNs
            $row['prepareBody'] = $reader.preparedNs - $reader.startedNs
            $row['returnToUi'] = $reader.applyingNs - $reader.preparedNs
            $row['render'] = $sample.drawnNs - $reader.applyingNs
        }
        $row['lockWait'] = $lockWait
        $row['active'] = $active
        $overlap = $null
        if ($lockClock) {
            while ($pageIndex -lt $Run.backfill.Count -and $Run.backfill[$pageIndex].endNs -le $sample.startNs) { $pageIndex++ }
            $overlap = Get-LockOverlap $sample.calls $Run.backfill $pageIndex
        }
        foreach ($field in 'lookup', 'write', 'countBefore', 'commit', 'countAfter', 'status') {
            $row["overlap_$field"] = $lockClock ? $overlap[$field] : $null
        }
        foreach ($part in 'capture', 'missCapture', 'gap') { $row[$part] = $copies[$part] }
        $row['drawn'] = $sample.drawnNs - $sample.startNs
        if ($Run.schema -ge 5) {
            $row['ready'] = $sample.readyNs - $sample.startNs
            $row['uiCheck'] = $sample.readyNs - $sample.drawnNs
            $row['handoff'] = $sample.firstCopyStartNs - $sample.readyNs
            $row['firstCopy'] = $sample.firstCopyEndNs - $sample.firstCopyStartNs
            $row['firstMatchIndex'] = $sample.firstMatchIndex
            $row['dwmFlush'] = $sample.dwmFlushNs
            $row['retry'] = $sample.visibleNs - $sample.firstCopyEndNs
            $row['observer'] = $sample.visibleNs - $sample.readyNs
        }
        [pscustomobject] $row
    }
    if ($Run.scenario -ceq 'sync') {
        $last = $Run.samples | Where-Object trial -EQ ($rounds - 1) | Select-Object -First 1
        Assert-That ($Run.backfill[0].startNs -le $Run.samples[1].settledNs -and
            $Run.backfill[-1].endNs -ge $last.startNs) 'The sync did not last for the whole launch.'
    }
}

# Conditions under which the times say little about the app.
function Get-Flags($Run) {
    if (-not $Run.smoke -and [Math]::Abs($Run.startHost.width - 960) -le 1) { 'in a compact window' }
    foreach ($at in $Run.startHost, $Run.endHost) {
        if ($at.battery) { 'on battery' }
        if ($at.saver) { 'saving power' }
        if ($at.remote) { 'used from another computer' }
        if ($at.debugger) { 'under a debugger' }
        if ($at.emulated) { 'on an emulated processor' }
        if (-not $at.animations) { 'without animations' }
        if ($at.machine -match 'virtual|vmware|qemu|kvm|xen|parallels|bochs') { 'in a virtual machine' }
    }
    if ($Run.otherWork -gt 0.2) { 'beside busy programs' }
}

# ---- Report

# Nearest-rank percentile, without interpolation.
function Get-Rank([long[]] $Values, [int] $Rank) {
    $sorted = [long[]] $Values.Clone()
    [Array]::Sort($sorted)
    $sorted[[int] [Math]::Floor(($Rank * $sorted.Count - 1) / 100)]
}

function Get-P95([long[]] $Values) { Get-Rank $Values 95 }

function Format-Time($Ns) { $null -eq $Ns ? '' : ($Ns / 1e6).ToString('0.0', [cultureinfo]::InvariantCulture) }

function Get-Limit([string] $Name) { if ($Name -cmatch '^(thread|archive|undo)') { 100 } elseif ($Name -cmatch '^(search|typed)') { 250 } }

# One line per action, idle and during a sync. "misses" counts the attempts with a copy before the result. Only those have a hidden time.
# "writing" are the attempts that met a page being written, if the engine says when it wrote.
function Get-Summary($Rows) {
    foreach ($group in $Rows | Where-Object trial -GE 0 | Group-Object load, name | Sort-Object Name) {
        $load, $name = $group.Values
        $sets = [ordered]@{ all = $group.Group }
        if ($null -ne $group.Group[0].writing) { $sets.writing = $group.Group.Where({ $_.writing -gt 0 }) }
        foreach ($set in $sets.Keys) {
            $members = $sets[$set]
            $line = [ordered]@{ load = $load; action = $name; attempts = $set; n = $members.Count; limit = Get-Limit $name }
            foreach ($column in @('visible', 'hidden', 'capture', 'stored') + $phases + @('lockWait', 'active')) {
                $values = @(foreach ($member in $members) { if ($null -ne $member.$column) { $member.$column } })
                $line[$column] = $values.Count -gt 0 ? (Get-P95 $values) : $null
                if ($column -ceq 'hidden') { $line.misses = $values.Count }
            }
            [pscustomobject] $line
        }
    }
}

# Rendered runs after submission to the compositor. Its timestamp cannot prove the
# picture was still absent. With no missed copy we can only start at the input.
function Get-ScreenBounds($Rows) {
    foreach ($group in $Rows | Where-Object trial -GE 0 | Group-Object load, name | Sort-Object Name) {
        $load, $name = $group.Values
        $members = $group.Group
        $hits, $misses = $members.Where({ $null -eq $_.hidden }, 'Split')
        # Rank both endpoints over the same attempts, including every first-copy hit.
        $lower = Get-P95 $members.ForEach({ $_.hidden ?? 0L })
        $upper = Get-P95 $members.visible
        $limit = Get-Limit $name
        $result = if ($null -eq $limit) { 'none' }
            elseif ($upper -lt $limit * 1e6) { 'meets' }
            elseif ($lower -ge $limit * 1e6) { 'misses' }
            else { 'overlaps' }
        [pscustomobject] [ordered]@{
            load = $load; action = $name; hits = $hits.Count; misses = $misses.Count
            lower = $lower; upper = $upper; limit = $limit; result = $result
            drawn = Get-P95 $members.drawn
            onHit = ($hits.Count -and $null -ne $hits[0].capture) ? (Get-P95 $hits.capture) : $null
            afterMiss = ($misses.Count -and $null -ne $misses[0].capture) ? (Get-P95 $misses.capture) : $null
        }
    }
}

function Get-ReaderTimes($Rows, [switch] $ByMailbox) {
    $opens = $Rows | Where-Object { $_.trial -ge 0 -and $null -ne $_.prepareBody }
    $keys = @('load', 'name')
    if ($ByMailbox) {
        # Match only the two synthetic conversations for this size. Never print a receipt target.
        $keys += {
            $ordinal = [array]::IndexOf($threads, $_.name.Substring(7))
            if ($ordinal -ge 0 -and $_.target -ceq ('work-t{0:D6}' -f $ordinal)) { 'work' }
            elseif ($ordinal -ge 0 -and $_.target -ceq ('personal-t{0:D6}' -f $ordinal)) { 'personal' }
            else { 'unknown' }
        }
    }
    foreach ($group in $opens | Group-Object -Property $keys | Sort-Object Name) {
        $load, $name, $mailbox = $group.Values
        $line = [ordered]@{ load = $load; action = $name }
        if ($ByMailbox) { $line.mailbox = $mailbox }
        $line.n = $group.Count
        if ($ByMailbox) { $line.lower = Get-P95 $group.Group.ForEach({ $_.hidden ?? 0L }) }
        foreach ($column in 'queue', 'engine', 'decode', 'afterDecode', 'prepareBody', 'returnToUi', 'render', 'screen', 'visible') {
            $line[$column] = Get-P95 $group.Group.$column
        }
        [pscustomobject] $line
    }
}

function Get-ObserverTimes($Rows) {
    foreach ($group in $Rows | Where-Object trial -GE 0 | Group-Object load, name | Sort-Object Name) {
        $load, $name = $group.Values
        $members = $group.Group
        $hits, $misses = $members.Where({ $_.firstMatchIndex -eq 1 }, 'Split')
        [pscustomobject] [ordered]@{
            load = $load; action = $name; n = $members.Count; hits = $hits.Count
            hitRate = ($hits.Count / $members.Count).ToString('0.0%', [cultureinfo]::InvariantCulture)
            matchIndex = Get-P95 $members.firstMatchIndex
            ready = Get-P95 $members.ready
            uiCheck = Get-P95 $members.uiCheck
            handoff = Get-P95 $members.handoff
            firstCopy = Get-P95 $members.firstCopy
            observer = Get-P95 $members.observer
            misses = $misses.Count
            retry = $misses.Count ? (Get-P95 $misses.retry) : $null
            dwmFlush = $misses.Count ? (Get-P95 $misses.dwmFlush) : $null
        }
    }
}

# One line per part, named in the given column.
function Get-Spread([string] $Column, $Times) {
    foreach ($part in $Times.Keys) {
        $values = $Times[$part]
        $some = $values.Count -gt 0
        [pscustomobject] [ordered]@{ $Column = $part; n = $values.Count; p50 = $some ? (Get-Rank $values 50) : $null
            p95 = $some ? (Get-P95 $values) : $null; max = $some ? (Get-Rank $values 100) : $null }
    }
}

# What looking at the screen cost, over all actions. Older receipts do not say.
function Get-CopyTimes($Rows) {
    $rounds = @($Rows | Where-Object { $_.trial -ge 0 -and $null -ne $_.capture })
    if ($rounds.Count -eq 0) { return }
    $times = [ordered]@{}
    foreach ($part in 'missCapture', 'gap', 'capture') { $times[$part] = @($rounds.ForEach({ $_.$part }).Where({ $null -ne $_ })) }
    Get-Spread copy $times
}

# These counts describe which other UI work overlapped each action. They
# never filter attempts or change their elapsed time.
function Get-LayoutCounts($Runs) {
    $events = foreach ($run in $Runs) {
        foreach ($attempt in $run.samples) {
            if ($attempt.trial -lt 0 -or -not $attempt.PSObject.Properties['layout'] -or $null -eq $attempt.layout) { continue }
            $layout = $attempt.layout
            $overlap = 0L
            if ($attempt.name -clike 'thread.*' -and $layout.mergeStartNs -gt 0 -and $layout.mergeEndNs -gt 0) {
                $reader = $attempt.calls[0].reader
                $from = [Math]::Max([long] $reader.preparedNs, [long] $layout.mergeStartNs)
                $to = [Math]::Min([long] $reader.applyingNs, [long] $layout.mergeEndNs)
                $overlap = [Math]::Max(0L, $to - $from)
            }
            [pscustomobject]@{
                overlap = $overlap
                load = $run.scenario; action = $attempt.name
                alreadyOpen = $layout.noticeOpen
                resized = [Math]::Abs($layout.listHeight - $layout.drawnHeight) -gt 0.1
                noticeBeforeDraw = $layout.noticeNs -gt 0 -and $layout.noticeNs -le $attempt.drawnNs
                mergeBeforeDraw = $layout.mergeStartNs -gt 0 -and $layout.mergeStartNs -le $attempt.drawnNs
                mergeBeforeCopy = $layout.mergeStartNs -gt 0 -and $layout.mergeStartNs -le $attempt.visibleNs
            }
        }
    }
    foreach ($group in $events | Group-Object load, action) {
        $row = [ordered]@{ load = $group.Group[0].load; action = $group.Group[0].action; n = $group.Count }
        foreach ($field in 'alreadyOpen', 'resized', 'noticeBeforeDraw', 'mergeBeforeDraw', 'mergeBeforeCopy') {
            $row[$field] = @($group.Group.Where({ $_.$field })).Count
        }
        if ($row.action -clike 'thread.*') {
            $row.waiting = @($group.Group.Where({ $_.overlap -gt 0 })).Count
            $row.maxOverlapMs = Format-Time (($group.Group.overlap | Measure-Object -Maximum).Maximum)
        }
        [pscustomobject]$row
    }
}

# Include every sync page. Wait and hold are durations. Commit times need a shared clock.
function Get-PageTimes($Runs) {
    $pages = @(foreach ($run in $Runs) { $run.backfill })
    if ($pages.Count -eq 0) { return }
    $times = [ordered]@{
        wait = @($pages.ForEach({ $_.waitNs }))
        hold = @($pages.ForEach({ $_.holdNs }))
        commit = @($pages.Where({ $_.commitStartNs -gt 0 }).ForEach({ $_.commitEndNs - $_.commitStartNs }))
    }
    $locks = @($pages.Where({ $null -ne $_.PSObject.Properties['lockTiming']?.Value }))
    if ($locks.Count) {
        Assert-That ($locks.Count -eq $pages.Count) 'Only some sync launches have lockTiming.'
        $shared = @($locks.Where({ $_.commitStartNs -gt 0 }))
        if ($shared.Count) {
            foreach ($stage in 'lookup', 'write', 'beforeCount', 'afterCount', 'status') {
                $times[$stage] = @($shared.ForEach({ $_.lockTiming."${stage}EndNs" - $_.lockTiming."${stage}StartNs" }))
            }
        }
    }
    $timed = @($pages.Where({ $null -ne $_.PSObject.Properties['pageTiming']?.Value }))
    if ($timed.Count) {
        Assert-That ($timed.Count -eq $pages.Count) 'Only some sync launches have pageTiming.'
        $times.prepare = @($timed.ForEach({ $_.pageTiming.prepareNs }))
        $times.transaction = @($timed.ForEach({ $_.pageTiming.transactionNs }))
        foreach ($group in 'at threshold, copied', 'other', 'unknown') { $times[$group] = [Collections.Generic.List[long]]::new() }
        foreach ($page in $timed) {
            $t = $page.pageTiming
            $group = if ($null -eq $t.walFrames -or $null -eq $t.automaticAt) { 'unknown' }
                elseif ($t.automaticAt -gt 0 -and $t.walFrames -ge $t.automaticAt -and $t.walCopied -eq $t.walFrames) { 'at threshold, copied' }
                else { 'other' }
            $times[$group].Add($t.transactionNs)
        }
    }
    Get-Spread page $times
}

function Format-Maintenance($Runs) {
    $pages = @(foreach ($run in $Runs) { $run.backfill })
    $covered = 0
    $known = 0
    $shortTails = [bigint]::Zero
    $sum = [ordered]@{ complete = 0; partial = 0; busy = 0; failed = 0; elapsedNs = 0 }
    $longest = [bigint]::Zero
    foreach ($page in $pages) {
        $m = $page.pageTiming.PSObject.Properties['maintenance']?.Value
        if ($null -eq $m) { continue }
        $covered++
        if ($null -ne $m.PSObject.Properties['shortTail']?.Value) {
            $known++
            $shortTails += [bigint]$m.shortTail
        }
        foreach ($field in @($sum.Keys)) { $sum[$field] = [bigint]$sum[$field] + [bigint]$m.$field }
        if ($longest -lt [bigint]$m.maxNs) { $longest = [bigint]$m.maxNs }
    }
    if ($covered) {
        "PASSIVE maintenance observed on $covered of $($pages.Count) sync pages. Each read covers worker outcomes since the previous read for that mailbox."
        'These observations do not identify which page triggered the work.'
        if ($known) { "Short tails near the automatic threshold triggered $shortTails attempts. Trigger counts recorded on $known of $($pages.Count) sync pages." }
        "Complete $($sum.complete), partial $($sum.partial), busy $($sum.busy), failed $($sum.failed). Total $($sum.elapsedNs) ns, longest $longest ns."
    }
}

# Everything that is missing before the targets count as met.
function Get-Shortfalls($Summary, $Runs, [string[]] $Flags) {
    if ($Runs | Where-Object smoke) { 'A smoke run measures nothing useful.' }
    foreach ($load in 'idle', 'sync') {
        $count = @($Runs | Where-Object scenario -CEQ $load).Count
        if ($count -lt 5) { "$count of at least 5 launches ($load)." }
    }
    if ($Flags.Count -gt 0) { "The computer ran $($Flags -join ', ')." }
    $known = [bool] ($Summary | Where-Object attempts -CEQ 'writing')
    if (-not $known) { 'Nobody knows which attempts met a page of the sync being written.' }
    foreach ($entry in (Get-Schedule 'idle' $false).ForEach({ $_.Split(' ')[1] }) | Select-Object -Unique) {
        if ($null -eq ($limit = Get-Limit $entry)) { continue }
        foreach ($pair in ('idle', 'all'), ('sync', 'all'), ('sync', 'writing')) {
            $load, $set = $pair
            if ($set -ceq 'writing' -and -not $known) { continue }
            $line = $Summary | Where-Object { $_.load -ceq $load -and $_.action -ceq $entry -and $_.attempts -ceq $set }
            $label = "$entry, $load, ${set}:"
            if ($null -eq $line -or $line.n -lt 100) { "$label $($null -eq $line ? 0 : $line.n) of at least 100 attempts."; continue }
            if ($line.visible -ge $limit * 1e6) { "$label visible after $(Format-Time $line.visible) ms, not below $limit." }
            if ($entry -cmatch '^(archive|undo)' -and $line.stored -ge $limit * 1e6) {
                "$label stored after $(Format-Time $line.stored) ms, not below $limit."
            }
        }
    }
}

function Read-Receipts([string[]] $Paths) {
    $files = @(foreach ($path in $Paths) { Get-ChildItem -Path $path -File | Where-Object Extension -EQ '.json' })
    if ($files.Count -eq 0) { throw 'There are no receipts.' }
    foreach ($file in $files) {
        $json = Get-Content -Raw -LiteralPath $file.FullName
        @{ Name = $file.BaseName; Json = $json; Run = $json | ConvertFrom-Json }
    }
}

# Everything but labels, counts, rates and limits is a time.
function Format-Lines($Lines) {
    $Lines | ForEach-Object {
        $line = [ordered]@{}
        foreach ($field in $_.PSObject.Properties) {
            $line[$field.Name] = $field.Name -cin 'load', 'action', 'mailbox', 'attempts', 'n', 'limit', 'hits', 'misses', 'hitRate', 'matchIndex', 'result', 'page', 'copy' ? $field.Value : (Format-Time $field.Value)
        }
        [pscustomobject] $line
    } | Format-Table -Property * -AutoSize | Out-String -Width 220
}

function Write-Report([object[]] $Items) {
    $rows = @(foreach ($item in $Items) {
        try {
            Assert-Numbers $item.Json
            Test-Receipt $item.Run $Smoke $item.Name -Compact:$CompactProfile
        }
        catch { throw "$($item.Name) does not count. $($_.Exception.Message)" }
    })
    $runs = @($Items.ForEach({ $_.Run }))
    foreach ($run in $runs) {
        Assert-That ($run.schema -eq $runs[0].schema -and $run.build -ceq $runs[0].build -and $run.fixture -ceq $runs[0].fixture -and
            (Get-HostKey $run.startHost) -ceq (Get-HostKey $runs[0].startHost)) 'The receipts are from different builds, computers or settings.'
    }
    Assert-That (@($runs.enteredNs | Select-Object -Unique).Count -eq $runs.Count) 'A launch appears twice.'
    $pageTimes = @(Get-PageTimes $runs)
    $flags = [string[]] @($runs | ForEach-Object { Get-Flags $_ } | Select-Object -Unique)
    $at = $runs[0].startHost
    $Smoke ? 'Smoke run. It measures nothing useful.' : '50,000 synthetic messages.'
    "Build $($runs[0].build), fixture $($runs[0].fixture)"
    "Windows $($at.system) on $($at.machine)"
    "$($at.processor), $($at.cores) logical processors, $([Math]::Round($at.memoryBytes / 1GB)) GB, $($at.graphics -join ' and ')"
    "Window of $($at.width) by $($at.height) at $($at.scale * 100)%, display at $($at.refresh) Hz"
    if ($runs[0].schema -ge 6) {
        "Inbox $($at.layout), list width $($at.listWidth), mailboxes $($at.mailboxes), contact $($at.contact)"
    }
    if ($flags.Count -gt 0) { "Not a benchmark: the computer ran $($flags -join ', ')." }

    'The start in ms after the request, and the memory of the process in MB.'
    $Items | ForEach-Object {
        $run = $_.Run
        $line = [ordered]@{ launch = $_.Name; 'Windows up' = "$($run.startHost.uptimeSeconds) s" }
        foreach ($step in 'entered', 'window', 'loaded', 'opened') { $line[$step] = Format-Time ($run."${step}Ns" - $run.requestedNs) }
        $line.visible = Format-Time ($run.samples[0].visibleNs - $run.requestedNs)
        foreach ($moment in $run.memory) { $line["MB at $($moment.at)"] = [int] ($moment.workingSetBytes / 1MB) }
        $last = $run.memory[-1]
        $line['MB at most'] = [int] ($last.peakWorkingSetBytes / 1MB)
        $line['MB private'] = [int] ($last.privateBytes / 1MB)
        $line['MB managed'] = [int] ($last.managedBytes / 1MB)
        $line['MB to measure'] = [int] ($last.instrumentBytes / 1MB)
        $line['pages of sync'] = $run.backfill.Count
        [pscustomobject] $line
    } | Format-Table -Property * -AutoSize | Out-String -Width 220

    $summary = @(Get-Summary $rows)
    if ($summary.Count -gt 0) {
        'Input to composed screen, p95 bounds in ms across all measured attempts.'
        'Lower uses zero for a first-copy hit and the start of the last nonmatching copy for a miss. Upper is visible, including capture.'
        'Drawn is the p95 from input to the Rendered callback. It runs after frame submission and may follow the screen change.'
        if ($runs[0].schema -ge 3) {
            'OnHit and afterMiss give the p95 duration of the first matching copy, split by whether the first copy matched.'
        }
        else { 'These receipts have no copy durations. Hits are inferred when hiddenNs equals drawnNs.' }
        'Meets requires upper below the limit. Misses means lower reached the limit. Overlaps is inconclusive. Comparisons use unrounded times.'
        'Release checks still require visible below the limit and check storage separately.'
        Format-Lines (Get-ScreenBounds $rows)
        if ($runs[0].schema -ge 5) {
            'Screen observer, p95 in ms. HitRate counts first-copy matches across all measured attempts. MatchIndex is the p95 copy number, starting at 1.'
            'Ready runs from input through the UI check. UiCheck starts at drawn. Handoff ends when the first copy begins. Observer runs from ready to visible.'
            'FirstCopy includes hits and misses. For misses only, retry runs from the first copy end through visible and includes the cumulative DwmFlush wait.'
            Format-Lines (Get-ObserverTimes $rows)
        }
        else { 'Observer timings and match indices were not recorded in these receipts.' }
        'The p95 of each action in ms, from the input to a copy of the screen that shows the result.'
        'Every column has its own p95, so the parts do not add up.'
        if ($runs[0].schema -ge 2) {
            'LockWait and active cover the full engine calls, including archive persistence. Active excludes time waiting for the store lock.'
        }
        'Hidden is the start of the last copy without the result. It covers only the attempts under misses. In the others the first copy showed it.'
        if ($runs[0].schema -ge 3) { 'Capture is how long Windows took for the first copy with the result. Visible includes it.' }
        Format-Lines $summary
        if ($runs[0].schema -ge 7) {
            'Cached opens, p95 in ms. Queue precedes the binding call. Decode reads its JSON result.'
            'Apply is split into afterDecode, prepareBody on the worker, returnToUi and render through the first submitted result frame.'
            Format-Lines (Get-ReaderTimes $rows)
            'Same opens by synthetic mailbox. Lower and visible bound p95. The combined rows above determine the result.'
            Format-Lines (Get-ReaderTimes $rows -ByMailbox)
        }
        if ($runs[0].schema -ge 4) {
            'Undo from memory. Restored ends at the list merge. Confirmed includes the write, the new page and the wait for the window to settle.'
            foreach ($group in $rows | Where-Object { $_.trial -ge 0 -and $_.name -clike 'undo*' } | Group-Object load, name) {
                $previews = @($group.Group.Where({ $null -ne $_.restored }))
                $p95 = if ($previews.Count) {
                    " p95 restored $(Format-Time (Get-P95 $previews.restored)) ms, confirmed $(Format-Time (Get-P95 $previews.confirmed)) ms."
                }
                "$($group.Name) restored $($previews.Count) of $($group.Count).$p95"
            }
        }
        $layout = @(Get-LayoutCounts $runs)
        if ($layout.Count) {
            $actions = $layout.Where({ $_.action -cnotlike 'thread.*' })
            if ($actions.Count) {
                'Archive and Undo counts. The list height is compared at input and first draw. Merge means applying a refreshed page.'
                $actions | Format-Table -Property * -AutoSize | Out-String -Width 220
            }
            $reads = $layout.Where({ $_.action -clike 'thread.*' })
            if ($reads.Count) {
                'First list update after opening a conversation. Waiting counts updates overlapping the return to the UI thread.'
                $reads | Format-Table load, action, n, mergeBeforeDraw, mergeBeforeCopy, waiting, maxOverlapMs -AutoSize | Out-String -Width 220
            }
        }
        $copyTimes = @(Get-CopyTimes $rows)
        if ($copyTimes.Count -gt 0) {
            'Copies of the screen in ms, all actions. MissCapture is the last copy without the result, gap the time until the next copy began.'
            Format-Lines $copyTimes
        }
        $back = @($rows | Where-Object { $_.trial -ge 0 -and $_.name -clike 'archive*' -and $_.returned }).Count
        if ($back -gt 0) { "An archived conversation was in the list again for a moment in $back attempts." }
        if ($rows | Where-Object { $_.load -ceq 'sync' -and $null -eq $_.writing } | Select-Object -First 1) {
            'This engine does not say when it wrote a page of the sync, so nobody knows which attempts met one.'
        }
    }
    if ($pageTimes.Count -gt 0) {
        'Sync pages in ms, including warm-up. Wait and hold measure the engine lock. Commit covers the page write.'
        if ($pageTimes.page -ccontains 'transaction') {
            'Prepare ends when the transaction commit begins. Transaction measures the commit call. The last three rows group that time by WAL state.'
            '"at threshold, copied" means the WAL reached or exceeded the enabled automatic checkpoint threshold and all frames were copied. Correlation only.'
        }
        Format-Lines $pageTimes
        if ($pageTimes.page -ccontains 'lookup') {
            $longest = @(foreach ($group in $rows | Where-Object {
                $_.trial -ge 0 -and $null -ne $_.overlap_lookup -and $null -ne $_.lockWait -and $_.name -cmatch '^(archive|undo)'
            } | Group-Object name) {
                $worst = $group.Group | Sort-Object lockWait -Descending | Select-Object -First 1
                [pscustomobject]@{action = $worst.name; lockWait = $worst.lockWait; lookup = $worst.overlap_lookup;
                    write = $worst.overlap_write; countBefore = $worst.overlap_countBefore; commit = $worst.overlap_commit;
                    countAfter = $worst.overlap_countAfter; status = $worst.overlap_status}
            })
            if ($longest.Count) {
                'Longest lock wait per action in ms, with sync intervals overlapping its native calls. Counts and commit are inside write.'
                'Overlap includes time outside the wait and does not establish which operation blocked the action.'
                Format-Lines $longest
            }
        }
        if ($pageTimes.page -ccontains 'transaction') { Format-Maintenance $runs }
    }
    if ($Csv) { $rows | Export-Csv -LiteralPath $Csv -NoClobber }
    if ($RequireTargets) {
        $missing = @(Get-Shortfalls $summary $runs $flags)
        $missing
        Assert-That ($missing.Count -eq 0) 'The targets are not met.'
        'Every target is met.'
    }
}

# ---- Self-test

# A small receipt that holds together, as if read from a file. The times are made up.
function New-Receipt([string] $Scenario) {
    $ms = 1000000L
    $script:made += 1000000 * $ms
    $origin = $script:made
    $time = $origin
    $samples = @(foreach ($entry in Get-Schedule $Scenario $true) {
        $trial, $name = $entry.Split(' ')
        $start = $time
        $done = $start + ($name -ceq 'start' ? 400 : 2) * $ms
        $calls = @(foreach ($op in Get-Needed $name) {
            $issued = $done + $ms
            $done = $issued + 10 * $ms
            @{ op = $op; limit = $op -ceq 'list' ? 50 : $null; engineNs = 5 * $ms; commandWaitNs = 2 * $ms; issuedNs = $issued; startedNs = $issued + $ms
                encodedNs = $issued + 2 * $ms; returnedNs = $issued + 9 * $ms; decodedNs = $done }
        })
        $drawn = $name -clike 'archive*' ? $start + 3 * $ms : $done + 4 * $ms
        $time = $drawn + 300 * $ms
        @{ name = $name; serial = 0; trial = [int] $trial; target = ''; copies = 12; ink = 900; alike = 0.1; returned = $false; calls = $calls
            startNs = $start; receivedNs = $start + $ms; drawnNs = $drawn; hiddenNs = $drawn + $ms; hiddenEndNs = $drawn + 3 * $ms
            visibleStartNs = $drawn + 4 * $ms; visibleNs = $drawn + 9 * $ms; settledNs = $drawn + 20 * $ms }
    })
    for ($n = 0; $n -lt $samples.Count; $n++) { $samples[$n].serial = $n + 1 }
    $pages = @(if ($Scenario -ceq 'sync') {
        for ($n = 1; $n -lt $samples.Count; $n++) {
            $start = $samples[$n].startNs
            @{ accountId = ('work', 'personal')[($n - 1) % 2]; next = 25000 + 12 * (1 + (($n - 1) -shr 1)); messages = 12
                debugAssertions = $false; waitNs = $ms; holdNs = 4 * $ms; startNs = $start; commitStartNs = $start + 2 * $ms
                commitEndNs = $start + 5 * $ms; endNs = $start + 8 * $ms }
        }
    })
    $at = @{ machine = 'Test'; processor = 'Test'; graphics = @('Test'); cores = 8; memoryBytes = 16GB; system = '10.0.1.1'; refresh = 60
        uptimeSeconds = 60; emulated = $false; battery = $false; saver = $false; remote = $false; debugger = $false; animations = $true
        textScale = 1; dark = $false; width = 1100; height = 640; scale = 1; readingPane = $false; singleLine = $true }
    @{
        schema = 3; platform = 'Windows'; endpoint = 'screenCopy'; scenario = $Scenario; smoke = $true; messages = 800; warmups = 2; rounds = 3
        build = 'a' * 64; fixture = 'b' * 64; managedDebug = $false; requestedNs = $origin; enteredNs = $origin + $ms; windowNs = $origin + 200 * $ms
        loadedNs = $origin + 300 * $ms; openedNs = $samples[0].calls[0].issuedNs; startHost = $at; endHost = $at
        otherWork = $Scenario -ceq 'start' ? $null : 0.01; samples = $samples; backfill = $pages; failure = $null
        memory = @(foreach ($moment in $Scenario -ceq 'start' ? @('start', 'end') : @('start', 'warm', 'end')) {
            @{ at = $moment; workingSetBytes = 200MB; peakWorkingSetBytes = 210MB; privateBytes = 150MB; managedBytes = 20MB; instrumentBytes = 5MB }
        })
    } | ConvertTo-Json -Depth 6 | ConvertFrom-Json
}

# The first Undo displays from memory. Its write and refresh finish after the screen copy.
function New-PreviewReceipt {
    $run = New-Receipt sync
    $run.schema = 4
    foreach ($step in $run.samples) {
        $step | Add-Member -NotePropertyMembers @{ restoredNs = 0L; confirmedNs = 0L }
    }
    $step = $run.samples[6]
    $step.restoredNs = $step.receivedNs + 1000000L
    foreach ($field in 'drawnNs', 'hiddenNs', 'hiddenEndNs', 'visibleStartNs', 'visibleNs', 'settledNs') {
        $step.$field -= 25000000L
    }
    $step.confirmedNs = $step.calls[1].decodedNs + 1000000L
    $run
}

function New-ObserverReceipt {
    $run = New-PreviewReceipt
    $run.schema = 5
    foreach ($step in $run.samples) {
        $step | Add-Member -NotePropertyMembers @{
            readyNs = $step.drawnNs + 500000L
            firstCopyStartNs = $step.hiddenNs; firstCopyEndNs = $step.hiddenEndNs
            firstMatchIndex = 2; dwmFlushNs = 750000L
            finalCopyStartNs = $step.settledNs + 150000000L; finalCopyEndNs = $step.settledNs + 155000000L
        }
        if ($step.restoredNs) { $step.confirmedNs = $step.finalCopyEndNs + 1 }
    }
    $hit, $single, $multiple = $run.samples.Where({ $_.name -ceq 'archive' -and $_.trial -ge 0 })
    $hit.firstMatchIndex = 1
    $hit.hiddenNs, $hit.hiddenEndNs, $hit.dwmFlushNs = $hit.drawnNs, 0L, 0L
    $hit.firstCopyStartNs, $hit.firstCopyEndNs = $hit.visibleStartNs, $hit.visibleNs
    # A matching copy may be the first stable one. Only the final copy need follow it.
    $single.copies = 3
    $single.settledNs = $single.visibleNs
    $multiple.firstMatchIndex = 3
    $multiple.firstCopyStartNs, $multiple.firstCopyEndNs = $multiple.readyNs, ($multiple.readyNs + 200000L)
    $multiple.dwmFlushNs = 1260000L
    $run
}

function Test-Observer {
    $run = New-ObserverReceipt
    $rows = @(Test-Receipt ($run | ConvertTo-Json -Depth 6 | ConvertFrom-Json) $true)
    $line = Get-ObserverTimes $rows | Where-Object action -CEQ 'archive'
    Assert-That ($line.n -eq 3 -and $line.hits -eq 1 -and $line.hitRate -ceq '33.3%' -and $line.matchIndex -eq 3 -and
        $line.ready -eq 3500000 -and $line.uiCheck -eq 500000 -and $line.handoff -eq 3500000 -and
        $line.firstCopy -eq 5000000 -and $line.observer -eq 8500000 -and $line.misses -eq 2 -and
        $line.retry -eq 8300000 -and $line.dwmFlush -eq 1260000) 'Self-test: observer timing or hit rate.'
    $hit = $rows[17]
    $line = Get-ObserverTimes @($hit)
    Assert-That ($line.hitRate -ceq '100.0%' -and $null -eq $line.retry -and $null -eq $line.dwmFlush -and
        $hit.retry -eq 0 -and $hit.dwmFlush -eq 0 -and $hit.visible -eq 12000000 -and
        $hit.screen -eq $hit.uiCheck + $hit.handoff + $hit.firstCopy + $hit.retry) 'Self-test: first-copy hit.'
    $line = Get-ObserverTimes @($rows[23])
    Assert-That ($line.hitRate -ceq '0.0%' -and $line.retry -eq 6000000 -and $line.dwmFlush -eq 750000) 'Self-test: single miss.'
    foreach ($case in @(
        ('Invalid readyNs', 0, { $args[0].PSObject.Properties.Remove('readyNs') }),
        ('Invalid firstCopyStartNs', 1, { $args[0].firstCopyStartNs = $null }),
        ('Invalid firstCopyEndNs', 1, { $args[0].firstCopyEndNs = '15' }),
        ('Invalid firstMatchIndex', 1, { $args[0].firstMatchIndex = 2.5 }),
        ('Invalid dwmFlushNs', 1, { $args[0].dwmFlushNs = -1 }),
        ('Invalid finalCopyEndNs', 1, { $args[0].PSObject.Properties.Remove('finalCopyEndNs') }),
        ('Invalid first copy', 1, { $args[0].readyNs = $args[0].drawnNs - 1 }),
        ('Invalid first copy', 1, { $args[0].readyNs = $args[0].firstCopyStartNs + 1 }),
        ('Invalid first copy', 1, { $args[0].firstCopyEndNs = $args[0].firstCopyStartNs }),
        ('Invalid first copy', 1, { $args[0].firstMatchIndex = 0 }),
        ('Invalid first copy', 1, { $args[0].firstMatchIndex = $args[0].copies }),
        ('Invalid first copy', 1, { $args[0].copies = 3 }),
        ('Invalid first-copy hit', 17, { $args[0].dwmFlushNs = 1 }),
        ('Invalid first-copy hit', 17, { $args[0].firstCopyEndNs-- }),
        ('Invalid first-copy hit', 1, { $args[0].firstMatchIndex = 1 }),
        ('Invalid single miss', 17, { $args[0].firstMatchIndex = 2 }),
        ('Invalid single miss', 1, { $args[0].firstCopyStartNs++ }),
        ('Invalid earlier copies', 29, { $args[0].firstCopyEndNs = $args[0].hiddenNs + 1 }),
        ('Invalid DwmFlush time', 1, { $args[0].dwmFlushNs = 1000001L }),
        ('Invalid DwmFlush time', 29, { $args[0].dwmFlushNs = 1300001L }),
        ('Invalid quiet interval', 1, { $args[0].finalCopyStartNs-- }),
        ('Invalid quiet interval', 1, { $args[0].finalCopyEndNs = $args[0].finalCopyStartNs }),
        ('Invalid quiet interval', 6, { $args[0].confirmedNs = $args[0].finalCopyEndNs - 1 }),
        ('before the one before', 1, { $args[0].finalCopyEndNs = $args[1].samples[2].startNs + 1 })
    )) {
        $bad = New-ObserverReceipt
        & $case[2] ($bad.samples[$case[1]]) $bad
        $reason = try { [void] @(Test-Receipt $bad $true); 'none' } catch { $_.Exception.Message }
        Assert-That ($reason.Contains($case[0])) "Self-test: expected $($case[0]), got $reason."
    }
}

function Test-LockTiming($Report) {
    $run = New-Receipt sync
    foreach ($page in $run.backfill) {
        $start = $page.startNs
        $page | Add-Member -NotePropertyName lockTiming -NotePropertyValue ([pscustomobject]@{
            lookupStartNs = $start + 200000L; lookupEndNs = $start + 300000L
            writeStartNs = $start + 1500000L; beforeCountStartNs = $start + 1550000L
            beforeCountEndNs = $start + 1650000L; afterCountStartNs = $start + 5050000L
            afterCountEndNs = $start + 5150000L; writeEndNs = $start + 5250000L
            statusStartNs = $start + 6500000L; statusEndNs = $start + 6650000L
        })
    }
    [void] @(Test-Receipt $run $true)
    $text = & $Report $run
    Assert-That ($text.Contains('Longest lock wait per action') -and $text.Contains('countBefore')) 'The overlap table is missing.'
    $stages = @(Get-PageTimes $run)
    Assert-That (($stages | Where-Object page -CEQ write).p95 -eq 3750000L) 'Incorrect sync lock duration.'
    $calls = @(
        @{encodedNs = $start + 1600000L; returnedNs = $start + 2500000L},
        @{encodedNs = $start + 4500000L; returnedNs = $start + 6550000L}
    )
    $parts = Get-LockOverlap $calls $run.backfill 0
    Assert-That ($parts.lookup -eq 0 -and $parts.write -eq 1650000L -and $parts.countBefore -eq 50000L -and
        $parts.commit -eq 1000000L -and $parts.countAfter -eq 100000L -and $parts.status -eq 50000L) 'Incorrect overlap with two calls.'
    $page = $run.backfill[0]
    # Reject missing, partial and inverted intervals.
    $old = $page.lockTiming
    foreach ($case in @(
        ('Invalid lookupEndNs', { $args[0].lockTiming.lookupEndNs = 0L }),
        ('Invalid commitStartNs', { $args[0].lockTiming.beforeCountEndNs = $args[0].commitStartNs + 1 }),
        ('Invalid afterCountStartNs', { $args[0].lockTiming.PSObject.Properties.Remove('afterCountStartNs') }),
        ('Invalid statusEndNs', { $args[0].lockTiming.statusEndNs = $args[0].endNs + 1 }),
        ('Only some pages', { $args[0].lockTiming = $null })
    )) {
        $page.lockTiming = $old.PSObject.Copy()
        & $case[1] $page
        $reason = try { [void] @(Get-Commits $run); 'none' } catch { $_.Exception.Message }
        Assert-That ($reason.Contains($case[0])) "Self-test: expected $($case[0]), got $reason."
    }
    $page.lockTiming = $old
    foreach ($page in $run.backfill) {
        $page.commitStartNs = $page.commitEndNs = 0L
        foreach ($field in $page.lockTiming.PSObject.Properties.Name) { $page.lockTiming.$field = 0L }
    }
    [void] @(Test-Receipt $run $true)
    Assert-That ((Get-PageTimes $run).page -cnotcontains 'lookup') 'Invented lock intervals without a shared clock.'
}

function Test-PageTiming($Report) {
    $run = New-ObserverReceipt
    $legacy = & $Report $run
    Assert-That (-not $legacy.Contains('transaction')) 'Self-test: invented page timing in a schema 5 receipt.'
    foreach ($page in $run.backfill) { $page | Add-Member -NotePropertyName pageTiming -NotePropertyValue $null }
    [void] @(Test-Receipt $run $true)
    for ($n = 0; $n -lt $run.backfill.Count; $n++) {
        $page = $run.backfill[$n]
        $page.commitEndNs += 200000L
        $page.pageTiming = [pscustomobject]@{
            prepareNs = 200000L; transactionNs = (30 - $n) * 100000L
            walFrames = 1000 + $n; walCopied = 1000 + $n; automaticAt = 1000
        }
        $t = $page.pageTiming
        if ($n -in 20, 21) { $t.walCopied-- }
        if ($n -in 22, 23) { $t.walFrames = $t.walCopied = 999 }
        if ($n -in 24, 25) { $t.automaticAt = 0 }
        if ($n -in 26, 27) { $t.walFrames = $t.walCopied = $null }
        if ($n -in 28, 29) { $t.automaticAt = $null }
    }
    $run = $run | ConvertTo-Json -Depth 6 | ConvertFrom-Json
    $text = & $Report $run
    foreach ($expected in 'commit +30 +3\.2 +3\.2 +3\.2', 'prepare +30 +0\.2 +0\.2 +0\.2', 'transaction +30 +1\.5 +2\.9 +3\.0',
        'at threshold, copied +20 +2\.0 +2\.9 +3\.0', 'other +6 +0\.7 +1\.0 +1\.0', 'unknown +4 +0\.2 +0\.4 +0\.4') {
        Assert-That ($text -cmatch "(?m)^$expected *`$") "Self-test: the report lacks '$expected'."
    }
    $reason = try { [void] @(Get-PageTimes @($run, (New-ObserverReceipt))); 'none' } catch { $_.Exception.Message }
    Assert-That ($reason.Contains('Only some sync launches')) "Self-test: mixed page timing gave '$reason'."
    Assert-That (-not $text.Contains('PASSIVE')) 'Self-test: invented maintenance on legacy pages.'
    foreach ($n in 0..3) {
        $run.backfill[$n].pageTiming | Add-Member -NotePropertyName maintenance -NotePropertyValue $null
    }
    $run.backfill[0].pageTiming.maintenance = [pscustomobject]@{ shortTail = 2; complete = 2; partial = 1; busy = 0; failed = 0; elapsedNs = 12000000; maxNs = 9000000 }
    $run.backfill[1].pageTiming.maintenance = [pscustomobject]@{ complete = 0; partial = 0; busy = 0; failed = 0; elapsedNs = 0; maxNs = 0 }
    $run.backfill[2].pageTiming.maintenance = [pscustomobject]@{ complete = 1; partial = 0; busy = 2; failed = 4; elapsedNs = 8000000; maxNs = 2000000 }
    $run = $run | ConvertTo-Json -Depth 6 | ConvertFrom-Json
    $text = & $Report $run
    Assert-That ($text.Contains('PASSIVE maintenance observed on 3 of 30 sync pages') -and
        $text.Contains('Short tails near the automatic threshold triggered 2 attempts. Trigger counts recorded on 1 of 30 sync pages.') -and
        $text.Contains('Complete 3, partial 1, busy 2, failed 4. Total 20000000 ns, longest 9000000 ns.')) 'Self-test: worker deltas or coverage.'
    $wide = $run.backfill[0] | ConvertTo-Json | ConvertFrom-Json
    $wide.pageTiming.maintenance = '{"complete":18446744073709551615,"partial":0,"busy":0,"failed":0,"elapsedNs":18446744073709551615,"maxNs":1}' | ConvertFrom-Json
    Assert-PageTiming $wide.pageTiming 3200000
    $totals = (Format-Maintenance @(@{ backfill = @($wide, $wide) })) -join ' '
    Assert-That ($totals.Contains('Complete 36893488147419103230') -and $totals.Contains('Total 36893488147419103230 ns')) 'Self-test: wide worker totals.'
    $first = $run.backfill[0] | ConvertTo-Json
    foreach ($case in @(
        ('Invalid shortTail', { $args[0].pageTiming.maintenance.shortTail = 4 }),
        ('Invalid shortTail', { $args[0].pageTiming.maintenance.shortTail = -1 }),
        ('Invalid shortTail', { $args[0].pageTiming.maintenance.shortTail = '1' }),
        ('Invalid complete', { $args[0].pageTiming.maintenance = @() }),
        ('Invalid partial', { $args[0].pageTiming.maintenance.PSObject.Properties.Remove('partial') }),
        ('Invalid complete', { $args[0].pageTiming.maintenance.complete = -1 }),
        ('Invalid partial', { $args[0].pageTiming.maintenance.partial = 0.5 }),
        ('Invalid busy', { $args[0].pageTiming.maintenance.busy = $false }),
        ('Invalid failed', { $args[0].pageTiming.maintenance.failed = '1' }),
        ('Invalid elapsedNs', { $args[0].pageTiming.maintenance.elapsedNs = [bigint][uint64]::MaxValue + 1 }),
        ('Invalid maxNs', { $args[0].pageTiming.maintenance.maxNs = $null }),
        ('Inconsistent maintenance', { $args[0].pageTiming.maintenance.maxNs = 13000000 }),
        ('Inconsistent maintenance', { $args[0].pageTiming.maintenance.maxNs = 3999999 }),
        ('Inconsistent maintenance', { $args[0].pageTiming.maintenance.complete = $args[0].pageTiming.maintenance.partial = $args[0].pageTiming.maintenance.shortTail = 0 }),
        ('Only some pages', { $args[0].PSObject.Properties.Remove('pageTiming') }),
        ('Only some pages', { $args[0].pageTiming = $null }),
        ('Missing prepareNs', { $args[0].pageTiming = 'bad' }),
        ('Missing transactionNs', { $args[0].pageTiming.PSObject.Properties.Remove('transactionNs') }),
        ('Invalid prepareNs', { $args[0].pageTiming.prepareNs = $null }),
        ('Invalid prepareNs', { $args[0].pageTiming.prepareNs = -1L }),
        ('Invalid transactionNs', { $args[0].pageTiming.transactionNs = '1' }),
        ('exceed the page write', { $args[0].pageTiming.transactionNs++ }),
        ('Missing walCopied', { $args[0].pageTiming.PSObject.Properties.Remove('walCopied') }),
        ('Invalid walFrames', { $args[0].pageTiming.walFrames = 1.5 }),
        ('Invalid walCopied', { $args[0].pageTiming.walCopied = $false }),
        ('Invalid automaticAt', { $args[0].pageTiming.automaticAt = 4294967296L }),
        ('Inconsistent WAL', { $args[0].pageTiming.walCopied++ }),
        ('Inconsistent WAL', { $args[0].pageTiming.walFrames = $null })
    )) {
        $run.backfill[0] = $first | ConvertFrom-Json
        & $case[1] $run.backfill[0]
        $reason = try { [void] @(Get-Commits $run); 'none' } catch { $_.Exception.Message }
        Assert-That ($reason.Contains($case[0])) "Self-test: expected $($case[0]), got $reason."
    }
    $run.backfill[0] = $first | ConvertFrom-Json
    foreach ($page in $run.backfill) { $page.commitStartNs = $page.commitEndNs = 0L }
    [void] @(Test-Receipt $run $true)
    $run.backfill[0].pageTiming.transactionNs = 8000000L
    $reason = try { [void] @(Get-Commits $run); 'none' } catch { $_.Exception.Message }
    Assert-That ($reason.Contains('exceed the page write')) "Self-test: timing outside the call gave '$reason'."
}

function Test-LaunchDeadline {
    $program = Join-Path $PSHOME ($IsWindows ? 'pwsh.exe' : 'pwsh')
    foreach ($slow in $false, $true) {
        $start = [Diagnostics.ProcessStartInfo]::new($program)
        $start.UseShellExecute = $false
        $start.CreateNoWindow = $true
        foreach ($arg in '-NoProfile', '-NonInteractive', '-Command', ($slow ? 'Start-Sleep -Seconds 30' : 'exit 7')) {
            $start.ArgumentList.Add($arg)
        }
        $child = [Diagnostics.Process]::Start($start)
        try {
            if ($slow) {
                $expired = $false
                try { [void] (Wait-Benchmark $child ([timespan]::FromMilliseconds(50)) 'idle') }
                catch [TimeoutException] { $expired = $_.Exception.Message.StartsWith('idle (PID ') }
                Assert-That ($expired -and $child.HasExited) 'Smoke test left its child running or missed a timeout.'
            } else {
                $exit = Wait-Benchmark $child ([timespan]::FromSeconds(20)) 'seed'
                Assert-That ($exit -eq 7) 'Lost the benchmark exit code.'
            }
        }
        finally {
            if (-not $child.HasExited) { $child.Kill($true) }
            $child.Dispose()
        }
    }
}

function Test-InterruptedLaunch {
    # A receipt on disk is not a successful launch if the app failed to exit.
    function Invoke-App { throw [TimeoutException]::new('Shutdown timed out.') }
    $stores = [IO.Directory]::CreateTempSubdirectory('spoke-timeout-').FullName
    try {
        $folder = [IO.Directory]::CreateDirectory((Join-Path $stores 'trial')).FullName
        $receipt = Join-Path $stores 'idle.json'
        [IO.File]::WriteAllText((Join-Path $folder 'receipt.json'), '{}')
        [IO.File]::WriteAllText((Join-Path $folder 'fault.txt'), 'shutdown')
        $failed = $false
        try { Measure-Launch $stores trial idle smoke 'local' $receipt }
        catch [TimeoutException] { $failed = $true }
        Assert-That $failed 'A timeout was counted as a successful launch.'
        Assert-That ([IO.File]::ReadAllText($receipt) -ceq '{}') 'Lost the interrupted receipt.'
        Assert-That ([IO.File]::ReadAllText((Join-Path $stores 'idle.fault.txt')) -ceq 'shutdown') 'Lost the fault report.'
    }
    finally { Remove-Item -LiteralPath $stores -Recurse -Force }
}

function Test-Script {
    Test-LaunchDeadline
    Test-InterruptedLaunch
    $script:made = 0L
    Test-Observer
    $idle = @(Test-Receipt (New-Receipt idle) $true)
    $sync = @(Test-Receipt (New-Receipt sync) $true)
    [void] @(Test-Receipt (New-Receipt start) $true)
    foreach ($width in 960, 1100) {
        $panels = New-ObserverReceipt
        $panels.schema = 6
        $panels.startHost.width = $width
        $panels.startHost.singleLine = $false
        $panels.startHost | Add-Member -NotePropertyMembers @{
            layout = 'PreviewBelow'; mailboxes = $true; overlay = $false
            contact = ($width -eq 1100); listWidth = ($width -eq 960 ? 772 : 667)
        }
        $panels.endHost = $panels.startHost
        [void] @(Test-Receipt $panels $true)
        foreach ($field in 'singleLine', 'mailboxes', 'contact', 'overlay', 'readingPane', 'listWidth', 'layout') {
            $original = $panels.startHost.$field
            $panels.startHost.$field = $original -is [bool] ? (-not $original) : 0
            $reason = try { [void] @(Test-Receipt $panels $true); 'none' } catch { $_.Exception.Message }
            Assert-That ($reason.Contains('standard layout')) "Changed $field accepted at $width."
            $panels.startHost.$field = $original
        }
    }
    $panels.schema = 7
    foreach ($step in $panels.samples.Where({ $_.name -clike 'thread.*' })) {
        $call = $step.calls[0]
        $call | Add-Member -NotePropertyName reader -NotePropertyValue ([pscustomobject]@{
            startedNs = $call.decodedNs + 100000L; preparedNs = $call.decodedNs + 500000L; applyingNs = $call.decodedNs + 1500000L
        })
    }
    $measured = @(Test-Receipt $panels $true)
    $readerRows = @(Get-ReaderTimes $measured)
    Assert-That ($readerRows.Count -eq 3 -and $readerRows[0].queue -eq 1000000L -and $readerRows[0].decode -eq 1000000L -and
        $readerRows[0].afterDecode -eq 100000L -and $readerRows[0].prepareBody -eq 400000L -and
        $readerRows[0].returnToUi -eq 1000000L -and $readerRows[0].render -eq 2500000L) 'Self-test: reader timing split.'
    $open = $panels.samples.Where({ $_.name -ceq 'thread.single' -and $_.trial -eq 0 })[0].PSObject.Copy()
    $reader = $open.calls[0].reader
    $open | Add-Member -NotePropertyName layout -NotePropertyValue ([pscustomobject]@{
        noticeOpen = $false; listHeight = 470; drawnHeight = 0; noticeNs = 0L
        mergeStartNs = $reader.preparedNs - 500000L; mergeEndNs = $reader.applyingNs - 250000L
    })
    $during = [pscustomobject]@{ scenario = 'sync'; samples = @($open) }
    $trace = Get-LayoutCounts $during
    Assert-That ($trace.waiting -eq 1 -and $trace.maxOverlapMs -ceq '0.8') 'Self-test: clip the list update to the UI wait.'
    $open.layout.mergeStartNs = $reader.applyingNs
    $open.layout.mergeEndNs = $open.drawnNs
    $trace = Get-LayoutCounts $during
    Assert-That ($trace.waiting -eq 0 -and $trace.mergeBeforeDraw -eq 1 -and $trace.maxOverlapMs -ceq '0.0') 'Self-test: an update during render is outside the UI wait.'
    $open.layout.mergeStartNs = $open.layout.mergeEndNs = 0L
    $trace = Get-LayoutCounts $during
    Assert-That ($trace.waiting -eq 0 -and $trace.mergeBeforeDraw -eq 0 -and $trace.mergeBeforeCopy -eq 0) 'Self-test: no page update during a read.'
    $workOpen = ($measured | Where-Object { $_.trial -eq 0 -and $_.name -ceq 'thread.single' }).PSObject.Copy()
    $workOpen.target = 'work-t000001'
    $workOpen.hidden = $null
    $personalOpen = $workOpen.PSObject.Copy()
    $personalOpen.target = 'personal-t000001'
    $personalOpen.render = 11000000L
    $personalOpen.hidden = 13000000L
    $unknownOpen = $workOpen.PSObject.Copy()
    $unknownOpen.target = 'work-t000000'
    $warmup = $workOpen.PSObject.Copy()
    $warmup.trial = -1
    $warmup.render = 99000000L
    $examples = @($warmup, $workOpen, $personalOpen, $unknownOpen)
    $bins = @(Get-ReaderTimes $examples -ByMailbox)
    $combined = @(Get-ReaderTimes $examples)
    Assert-That ($bins.Count -eq 3 -and $combined.Count -eq 1 -and $combined[0].n -eq 3 -and
        $combined[0].render -eq 11000000L -and $combined[0].engine -eq $workOpen.engine -and
        ($bins | Where-Object mailbox -CEQ 'personal').lower -eq 13000000L -and
        ($bins | Where-Object mailbox -CEQ 'work').lower -eq 0L -and
        ($bins | Where-Object mailbox -CEQ 'work').render -eq 2500000L -and
        ($bins | Where-Object mailbox -CEQ 'unknown').n -eq 1 -and
        (Format-Lines $bins) -cnotmatch 't00000') 'Self-test: reader times by fixture mailbox.'
    $reader = $panels.samples[1].calls[0].reader
    foreach ($tick in 'startedNs', 'preparedNs', 'applyingNs') {
        $saved = $reader.$tick
        foreach ($invalid in 0L, [long]::MaxValue, $null) {
            $reader.$tick = $invalid
            $reason = try { [void] @(Test-Receipt $panels $true); 'none' } catch { $_.Exception.Message }
            Assert-That ($reason.Contains('reader time')) "Self-test: invalid reader time $tick."
        }
        $reader.$tick = $saved
    }
    $smallScreen = New-Receipt start
    $smallScreen.startHost.width = $smallScreen.endHost.width = 960
    [void] @(Test-Receipt $smallScreen $true)
    $smallScreen.smoke = $false
    $smallScreen.messages = 50000
    $smallScreen.warmups = 10
    $smallScreen.rounds = 120
    $reason = try { [void] @(Test-Receipt $smallScreen $false); 'none' } catch { $_.Exception.Message }
    Assert-That ($reason.Contains('standard layout')) 'A full run accepted a small test window.'
    [void] @(Test-Receipt $smallScreen $false -Compact)
    Assert-That (@(Get-Flags $smallScreen) -ccontains 'in a compact window') 'The compact run was not flagged.'
    $smallScreen.endHost.width = $smallScreen.startHost.width = 1100
    $reason = try { [void] @(Test-Receipt $smallScreen $false -Compact); 'none' } catch { $_.Exception.Message }
    Assert-That ($reason.Contains('standard layout')) 'A compact profile accepted a regular window.'
    $undo = $idle | Where-Object name -CEQ 'undo' | Select-Object -First 1
    $expected = [ordered]@{ received = 1; before = 2; queue = 2; encode = 2; engine = 10; bridge = 4; decode = 2; between = 1; apply = 4; screen = 9 }
    foreach ($phase in $phases) { Assert-That ($undo.$phase -eq $expected[$phase] * 1000000) "Self-test: $phase is $($undo.$phase)." }
    Assert-That ($undo.visible -eq 37000000 -and $undo.stored -eq 13000000) 'Self-test: undo.'
    $archive = $sync | Where-Object name -CEQ 'archive' | Select-Object -First 1
    Assert-That ($archive.visible -eq 12000000 -and $archive.stored -eq 13000000 -and $archive.engine -eq 0) 'Self-test: archive.'
    Assert-That ($archive.writing -eq 3000000 -and $null -eq $idle[1].writing) 'Self-test: writing.'
    Assert-That ((Get-P95 (1..100)) -eq 95 -and (Get-P95 (1..20)) -eq 19 -and (Get-P95 7) -eq 7) 'Self-test: p95.'

    $previewRun = New-PreviewReceipt
    $preview = @(Test-Receipt $previewRun $true)
    $seen = $preview[6]
    Assert-That ($seen.name -ceq 'undo' -and $seen.restored -eq 2000000 -and $seen.visible -eq 12000000 -and
        $seen.stored -eq 13000000 -and $seen.confirmed -eq 25000000 -and $seen.engine -eq 0 -and
        $seen.lockWait -eq 4000000 -and $seen.active -eq 6000000 -and $seen.writing -eq $archive.writing -and
        $null -eq $preview[12].confirmed -and $preview[12].engine -eq $undo.engine) 'Self-test: Undo preview.'
    foreach ($case in @(
        ('Invalid restoredNs', { $args[0].PSObject.Properties.Remove('restoredNs') }),
        ('Invalid confirmedNs', { $args[0].confirmedNs = $null }),
        ('Invalid confirmedNs', { $args[0].confirmedNs = '1' }),
        ('not confirmed', { $args[0].restoredNs = $args[0].startNs }),
        ('not confirmed', { $args[0].restoredNs = $args[0].drawnNs + 1 }),
        ('not confirmed', { $args[0].confirmedNs = $args[0].calls[1].decodedNs - 1 }),
        ('not confirmed', { $args[0].settledNs = $args[0].confirmedNs + 1 }),
        ('not confirmed', { $args[0].calls[1].issuedNs = $args[0].calls[0].decodedNs - 1 }),
        ('not confirmed', { $args[0].returned = $true }),
        ('not confirmed', { $args[1].samples[3].restoredNs = $args[1].samples[3].receivedNs }),
        ('Unexpected confirmation', { $args[0].restoredNs = 0L }),
        ('before its data', { $args[0].restoredNs = $args[0].confirmedNs = 0L }),
        ('before its data', { $args[1].schema = 3 }),
        ('before the one before', { $args[0].confirmedNs = $args[1].samples[7].startNs + 1 })
    )) {
        $run = New-PreviewReceipt
        & $case[1] $run.samples[6] $run
        $reason = try { [void] @(Test-Receipt $run $true); 'none' } catch { $_.Exception.Message }
        Assert-That ($reason.Contains($case[0])) "Self-test: expected '$($case[0])', got '$reason'."
    }

    # As the app writes it when the first copy already shows the result.
    $firstTry = { $args[0].hiddenNs, $args[0].hiddenEndNs = $args[0].drawnNs, 0L }

    # Each of these spoils a good receipt in one place. The reader has to notice, and for the right reason.
    $spoiled = @(
        ('no receipt of this benchmark', 'idle', { $args[0].endpoint = 'displayLinkTarget' }),
        ('launch failed', 'idle', { $args[0].failure = 'x' }),
        ('not a smoke run', 'idle', { $args[0].smoke = $false }),
        ('workload', 'idle', { $args[0].rounds = 2 }),
        ('for debugging', 'idle', { $args[0].managedDebug = $true }),
        ('what was measured', 'idle', { $args[0].build = '' }),
        ('window changed', 'idle', { $args[0].endHost.scale = 2 }),
        ('standard layout', 'idle', { $args[0].startHost.width = $args[0].endHost.width = 900 }),
        ('Memory', 'idle', { $args[0].memory = $args[0].memory[0..1] }),
        ('of 31 attempts', 'idle', { $args[0].samples = $args[0].samples[0..9] }),
        ('not the expected one', 'idle', { $args[0].samples[4].name = 'list.inbox' }),
        ('before the one before', 'idle', { $args[0].samples[3].settledNs = $args[0].samples[4].startNs + 1 }),
        ('thread.medium contradict', 'idle', { $args[0].samples[7].visibleNs = $args[0].samples[7].hiddenNs }),
        ('copies of thread.medium contradict', 'idle', { $args[0].samples[7].hiddenEndNs = $args[0].samples[7].hiddenNs }),
        ('copies of thread.medium contradict', 'idle', { $args[0].samples[7].hiddenEndNs = $args[0].samples[7].visibleStartNs + 1 }),
        ('copies of thread.medium contradict', 'idle', { $args[0].samples[7].visibleStartNs = $args[0].samples[7].visibleNs }),
        # The first copy cannot show the result if one was seen without it, nor start before the frame or in other units.
        ('copies of thread.medium contradict', 'idle', { $args[0].samples[7].hiddenEndNs = 0L }),
        ('copies of thread.medium contradict', 'idle', { & $firstTry $args[0].samples[7]; $args[0].samples[7].visibleStartNs = $args[0].samples[7].drawnNs - 1 }),
        ('copies of thread.medium contradict', 'idle', { & $firstTry $args[0].samples[7]; $args[0].samples[7].visibleStartNs /= 1000000 }),
        ('lack hiddenEndNs', 'idle', { $args[0].samples[7].PSObject.Properties.Remove('hiddenEndNs') }),
        ('lack visibleStartNs', 'idle', { $args[0].samples[7].PSObject.Properties.Remove('visibleStartNs') }),
        ('no picture', 'idle', { $args[0].samples[1].ink = 10 }),
        ('no picture', 'idle', { $args[0].samples[1].alike = 0.9 }),
        ('engine calls', 'idle', { $args[0].samples[6].calls = @($args[0].samples[6].calls[0]) }),
        ('Invalid lock wait', 'idle', { $args[0].samples[1].calls[0].commandWaitNs = 6000000L }),
        ('Invalid lock wait', 'idle', { $args[0].samples[1].calls[0].commandWaitNs = -1L }),
        ('Invalid lock wait', 'idle', { $args[0].samples[1].calls[0].PSObject.Properties.Remove('commandWaitNs') }),
        ('a call in', 'idle', { $args[0].samples[1].calls[0].engineNs = 9000000L }),
        ('older than its input', 'idle', { $args[0].samples[5].calls[0].issuedNs = 1L }),
        ('another size', 'idle', { $args[0].samples[2].calls[0].limit = 60 }),
        ('before its data', 'idle', { $args[0].samples[1].drawnNs = $args[0].samples[1].receivedNs }),
        ('without a sync', 'idle', { $args[0].backfill = (New-Receipt sync).backfill }),
        ('too few pages', 'sync', { $args[0].backfill = @() }),
        ('Page 3', 'sync', { $args[0].backfill[2].next = 25000 }),
        ('Only some pages', 'sync', { $args[0].backfill[4].commitStartNs = 0L }),
        ('outside its call', 'sync', { $args[0].backfill[4].commitEndNs = $args[0].backfill[4].endNs + 1 }),
        ('whole launch', 'sync', { $args[0].backfill = $args[0].backfill[0..5] }),
        ('start contradict', 'start', { $args[0].requestedNs-- })
    )
    foreach ($case in $spoiled) {
        $run = New-Receipt $case[1]
        & $case[2] $run
        $reason = try { [void] @(Test-Receipt $run $true); 'none' } catch { $_.Exception.Message }
        Assert-That ($reason.Contains($case[0])) "Self-test: expected '$($case[0])', got '$reason'."
    }

    Assert-That ($undo.lockWait -eq 4000000 -and $undo.active -eq 6000000) 'Self-test: both Undo calls must count.'
    Assert-That ($archive.lockWait -eq 2000000 -and $archive.active -eq 3000000) 'Self-test: the archive write must count.'
    $old = New-Receipt idle
    $old.schema = 1
    foreach ($call in $old.samples.calls) { $call.PSObject.Properties.Remove('commandWaitNs') }
    $legacy = @(Test-Receipt $old $true)
    Assert-That ($null -eq $legacy[1].lockWait -and $null -eq $legacy[1].active) 'Self-test: old runs have no lock timing.'


    # A copy that missed gives a lower bound. A first copy that shows the result gives none, and never changes visible.
    Assert-That ($archive.hidden -eq 4000000 -and $archive.missCapture -eq 2000000 -and $archive.gap -eq 1000000 -and
        $archive.capture -eq 5000000) 'Self-test: the copies.'
    $archives = { @($args[0].samples).Where({ $_.name -ceq 'archive' -and $_.trial -ge 0 }) }
    $summarize = { Get-Summary @(Test-Receipt $args[0] $true) | Where-Object action -CEQ 'archive' }
    $run = New-Receipt idle
    & $firstTry (& $archives $run)[0]
    $line = & $summarize $run
    Assert-That ($line.n -eq 3 -and $line.misses -eq 2 -and $line.hidden -eq 4000000 -and $line.visible -eq 12000000 -and
        $line.capture -eq 5000000) 'Self-test: one first copy with the result.'
    $hit = (& $archives $run)[0]
    $originalStart = $hit.visibleStartNs
    $hit.visibleStartNs = $hit.drawnNs + 1000000L
    $mixed = @(Test-Receipt $run $true)
    $bounds = @(Get-ScreenBounds ($mixed + $sync) | Where-Object action -CEQ 'archive')
    Assert-That ($bounds.Count -eq 2 -and $bounds[0].load -ceq 'idle' -and $bounds[0].hits -eq 1 -and $bounds[0].misses -eq 2 -and
        $bounds[0].onHit -eq 8000000 -and $bounds[0].afterMiss -eq 5000000 -and $bounds[0].drawn -eq 3000000 -and
        $bounds[0].lower -eq 4000000 -and $bounds[0].upper -eq 12000000 -and $bounds[0].result -ceq 'meets' -and
        $bounds[1].load -ceq 'sync' -and $bounds[1].hits -eq 0 -and $bounds[1].misses -eq 3 -and $null -eq $bounds[1].onHit) 'Self-test: bounds by load.'
    $hit.visibleStartNs = $originalStart

    # One miss in twenty cannot lift the lower p95. Two can. Compare before rounding.
    $first = $mixed | Where-Object { $_.name -ceq 'archive' -and $_.trial -eq 0 }
    $miss = $archive.PSObject.Copy()
    $miss.load, $miss.trial, $miss.hidden, $miss.visible = 'idle', 1, 100000000L, 108000000L
    $first.visible = 100000000L
    $line = Get-ScreenBounds (@($first) * 19 + $miss)
    Assert-That ($line.lower -eq 0 -and $line.upper -eq 100000000 -and $line.result -ceq 'overlaps') 'Self-test: a miss above p95.'
    $line = Get-ScreenBounds (@($first) * 18 + $miss + $miss)
    Assert-That ($line.lower -eq 100000000 -and $line.upper -eq 108000000 -and $line.result -ceq 'misses') 'Self-test: lower at the limit.'
    $first.visible--
    $line = Get-ScreenBounds @($first)
    Assert-That ($line.result -ceq 'meets' -and $null -eq $line.afterMiss) 'Self-test: upper just below the limit.'
    $first.name = 'typed.update'
    $first.drawn, $first.visible = 251000000L, 260000000L
    $line = Get-ScreenBounds @($first)
    Assert-That ($line.limit -eq 250 -and $line.lower -eq 0 -and $line.result -ceq 'overlaps') 'Self-test: a late callback cannot prove a miss.'
    Assert-That ((Get-ScreenBounds $idle | Where-Object action -CEQ 'list.inbox').result -ceq 'none') 'Self-test: an action without a limit.'
    $got = @(Get-CopyTimes @(Test-Receipt $run $true)).ForEach({ "$($_.copy) $($_.n) $($_.p95)" }) -join ', '
    $n = @($run.samples | Where-Object trial -GE 0).Count
    Assert-That ($got -ceq "missCapture $($n - 1) 2000000, gap $($n - 1) 1000000, capture $n 5000000") "Self-test: copies are $got."
    Assert-That (@(Get-LayoutCounts $run).Count -eq 0) 'Self-test: receipts before layout tracing.'
    $measured = (& $archives $run)[0]
    $measured | Add-Member -NotePropertyName layout -NotePropertyValue ([pscustomobject]@{
        noticeOpen = $false; listHeight = 470; drawnHeight = 420
        noticeNs = $measured.drawnNs; mergeStartNs = $measured.drawnNs + 1; mergeEndNs = $measured.visibleNs
    })
    $trace = @(Get-LayoutCounts $run)
    Assert-That ($trace.Count -eq 1 -and $trace[0].n -eq 1 -and $trace[0].alreadyOpen -eq 0 -and
        $trace[0].resized -eq 1 -and $trace[0].noticeBeforeDraw -eq 1 -and $trace[0].mergeBeforeDraw -eq 0 -and
        $trace[0].mergeBeforeCopy -eq 1) 'Self-test: the page merged after drawing but before copying.'
    # One attempt alone, without a miss: the parts stay empty instead of counting a blank.
    $got = @(Get-CopyTimes @(Test-Receipt $run $true).Where({ $_.name -ceq 'archive' -and $_.trial -eq 0 })).ForEach({ "$($_.copy) $($_.n) $($_.p95)" }) -join ', '
    Assert-That ($got -ceq 'missCapture 0 , gap 0 , capture 1 5000000') "Self-test: one attempt gives $got."
    foreach ($sample in & $archives $run) { & $firstTry $sample }
    $line = & $summarize $run
    Assert-That ($line.misses -eq 0 -and $null -eq $line.hidden -and $line.visible -eq 12000000) 'Self-test: a lower bound without evidence.'
    # Schema 2 has no cost of a copy, but tells a miss from the frame.
    $run.schema = 2
    foreach ($sample in $run.samples) { foreach ($field in 'hiddenEndNs', 'visibleStartNs') { $sample.PSObject.Properties.Remove($field) } }
    $rows = @(Test-Receipt $run $true)
    $line = $rows | Where-Object name -CEQ 'archive' | Select-Object -Last 1
    Assert-That ($null -eq $line.hidden -and $null -eq $line.capture -and $line.lockWait -eq 2000000 -and $rows[1].hidden -gt 0 -and
        @(Get-CopyTimes $rows).Count -eq 0) 'Self-test: copies in schema 2.'
    $line = Get-ScreenBounds $legacy | Where-Object action -CEQ 'archive'
    Assert-That ($line.misses -eq 3 -and $line.lower -eq 4000000 -and $line.upper -eq 12000000 -and
        $null -eq $line.afterMiss) 'Self-test: schema 1 misses without copy durations.'
    $line = Get-ScreenBounds $rows | Where-Object action -CEQ 'archive'
    Assert-That ($line.hits -eq 3 -and $line.lower -eq 0 -and $line.upper -eq 12000000 -and
        $null -eq $line.onHit) 'Self-test: schema 2 hits without copy durations.'

    foreach ($wrong in '1.5', '-1', '"1"', 'null') {
        $reason = try { Assert-Numbers "{`"at`":1,`"endNs`":7,`"startNs`": $wrong}"; 'none' } catch { $_.Exception.Message }
        Assert-That ($reason -ceq 'startNs is not a time or a size.') "Self-test: $wrong passed as a time."
    }
    Assert-Numbers (New-Receipt sync | ConvertTo-Json -Depth 6)

    # An engine without the right clock: the attempts count, but nothing says which of them met a page.
    $run = New-Receipt sync
    foreach ($page in $run.backfill) { $page.commitStartNs = $page.commitEndNs = 0L }
    Assert-That (-not (@(Test-Receipt $run $true) | Where-Object { $null -ne $_.writing })) 'Self-test: clock.'

    # The pages of the sync. Their times fall from page to page, so an unsorted or swapped column shows.
    $ms = 1000000L
    $run = New-Receipt sync
    for ($n = 0; $n -lt 30; $n++) {
        $page = $run.backfill[$n]
        $page.waitNs = 2 * (30 - $n) * $ms
        $page.holdNs = (100 + 3 * (30 - $n)) * $ms
        $page.commitEndNs = $page.commitStartNs + (30 - $n) * $ms
        $page.endNs = $page.startNs + 255 * $ms
    }
    [void] @(Test-Receipt $run $true)
    $show = { @($args[0]).ForEach({ "$($_.page) $($_.n) $($_.p50) $($_.p95) $($_.max)" }) -join ', ' }
    $got = & $show (Get-PageTimes $run)
    Assert-That ($got -ceq 'wait 30 30000000 58000000 60000000, hold 30 145000000 187000000 190000000, commit 30 15000000 29000000 30000000') `
        "Self-test: pages are $got."
    # One slow page of 60 stays above the p95, and the maximum still has it.
    $slow = New-Receipt sync
    $page = $slow.backfill[17]
    $page.waitNs, $page.holdNs, $page.commitEndNs, $page.endNs = (40 * $ms), (200 * $ms), ($page.commitStartNs + 150 * $ms), ($page.startNs + 250 * $ms)
    [void] @(Test-Receipt $slow $true)
    $got = & $show (Get-PageTimes @((New-Receipt idle), $slow, (New-Receipt sync)))
    Assert-That ($got -ceq 'wait 60 1000000 1000000 40000000, hold 60 4000000 4000000 200000000, commit 60 3000000 3000000 150000000') `
        "Self-test: the slow page gives $got."
    # Without the clock the commit has no values, and without a sync there is nothing to say.
    foreach ($page in $slow.backfill) { $page.commitStartNs = $page.commitEndNs = 0L }
    $got = & $show (Get-PageTimes $slow)
    Assert-That ($got -ceq 'wait 30 1000000 1000000 40000000, hold 30 4000000 4000000 200000000, commit 0   ') "Self-test: without the clock $got."
    Assert-That (@(Get-PageTimes @((New-Receipt idle), (New-Receipt start))).Count -eq 0) 'Self-test: pages without a sync.'
    $run = New-Receipt sync
    $run.backfill[3].PSObject.Properties.Remove('waitNs')
    $reason = try { [void] @(Test-Receipt $run $true); 'none' } catch { $_.Exception.Message }
    Assert-That ($reason.Contains('waitNs')) "Self-test: a page without its wait gave '$reason'."

    # An attempt of five seconds is slow, not wrong. It counts in the rows, the summary and the report.
    $late = New-Receipt sync
    $sample = $late.samples[-2]
    foreach ($later in $late.samples[-1], $late.samples[-2]) {
        foreach ($field in @($later.PSObject.Properties.Name) -clike '*Ns') {
            if ($later.serial -gt $sample.serial -or $field -cin 'hiddenNs', 'hiddenEndNs', 'visibleStartNs', 'visibleNs', 'settledNs') { $later.$field += 5000 * $ms }
        }
    }
    foreach ($call in $late.samples[-1].calls) { foreach ($field in 'issuedNs', 'startedNs', 'encodedNs', 'returnedNs', 'decodedNs') { $call.$field += 5000 * $ms } }
    $rows = @(Test-Receipt $late $true)
    Assert-That ($rows.Count -eq 31 -and $rows[-2].name -ceq 'archive' -and $rows[-2].visible -eq 5012 * $ms) 'Self-test: a slow attempt is missing.'
    $line = Get-Summary $rows | Where-Object { $_.action -ceq 'archive' -and $_.attempts -ceq 'all' }
    Assert-That ($line.n -eq 3 -and $line.visible -eq 5012 * $ms) 'Self-test: the summary leaves out a slow attempt.'

    # The report itself, whatever switches this check was started with.
    $Smoke, $CompactProfile, $RequireTargets, $Csv = $true, $false, $false, ''
    $report = {
        $lines = Write-Report @(@{ Name = 'made-up'; Run = $args[0]; Json = $args[0] | ConvertTo-Json -Depth 6 })
        ($lines -join "`n").Replace("`r", '')
    }
    $returned = New-Receipt idle
    foreach ($sample in $returned.samples | Where-Object { $_.trial -lt 0 -and $_.name -ceq 'archive' }) { $sample.returned = $true }
    Assert-That (-not (& $report $returned).Contains('An archived conversation')) 'Self-test: warm-up archive reappearances must not count.'
    $changed = $returned.samples | Where-Object { $_.trial -eq 0 -and $_.name -ceq 'archive' }
    $changed.returned = $true
    Assert-That ((& $report $returned).Contains('An archived conversation was in the list again for a moment in 1 attempts.')) `
        'Self-test: only measured archive reappearances count.'
    Test-PageTiming $report
    Test-LockTiming $report
    $measured = New-PreviewReceipt
    foreach ($field in 'restoredNs', 'confirmedNs', 'drawnNs', 'hiddenNs', 'hiddenEndNs', 'visibleStartNs', 'visibleNs', 'settledNs') {
        $measured.samples[18].$field = $measured.samples[18].startNs + ($measured.samples[6].$field - $measured.samples[6].startNs)
    }
    $text = & $report $measured
    Assert-That ($text.Contains('restored 1 of 3. p95 restored 2.0 ms, confirmed 25.0 ms.')) 'Self-test: the Undo summary includes a warmup or misses a preview.'
    Assert-That ($text.Contains('Observer timings and match indices were not recorded') -and -not $text.Contains('hitRate')) 'Self-test: invented legacy observer data.'
    $text = & $report (New-ObserverReceipt)
    Assert-That ($text -cmatch '(?m)^sync +archive +3 +1 +33\.3% +3 +3\.5 +0\.5 +3\.5 +5\.0 +8\.5 +2 +8\.3 +1\.3 *$') 'Self-test: observer report.'
    $text = & $report $late
    Assert-That ($text -cmatch '(?m)^sync +archive +all +3 +100 +5012\.0 ') 'Self-test: the report leaves out a slow attempt.'
    Assert-That ($text -cmatch '(?m)^load +action +hits +misses +lower +upper +limit +result +drawn +onHit +afterMiss *$' -and
        $text -cmatch '(?m)^sync +archive +0 +3 +5004\.0 +5012\.0 +100 +misses +3\.0 +5\.0 *$') 'Self-test: the report lacks the screen bounds.'
    Assert-That ($text -cmatch '(?m)^load +action +attempts +n +limit +visible +hidden +misses +capture +stored ' -and
        $text -cmatch '(?m)^sync +archive +all +3 +100 +5012\.0 +5004\.0 +3 +5\.0 ' -and
        $text -cmatch '(?m)^capture +\d+ +5\.0 +5\.0 +5\.0 *$') 'Self-test: the report lacks the copies.'
    foreach ($expected in 'page +n +p50 +p95 +max', 'wait +30 +1\.0 +1\.0 +1\.0', 'hold +30 +4\.0 +4\.0 +4\.0', 'commit +30 +3\.0 +3\.0 +3\.0') {
        Assert-That ($text -cmatch "(?m)^$expected *`$") "Self-test: the report lacks '$expected'."
    }
    $text = & $report $slow
    Assert-That ($text -cmatch '(?m)^commit +0 *$' -and $text -cmatch '(?m)^wait +30 +1\.0 +1\.0 +40\.0 *$' -and
        $text.Contains('does not say when it wrote')) 'Self-test: the report without the clock.'
    Assert-That (-not (& $report (New-Receipt idle)).Contains('Sync pages in ms')) 'Self-test: the report of an idle launch has pages.'

    # The targets, on made-up summaries: exactly at the limit is not below it.
    $names = @((Get-Schedule 'idle' $false).ForEach({ $_.Split(' ')[1] }) | Select-Object -Unique)
    $lines = { foreach ($set in ('idle', 'all'), ('sync', 'all'), ('sync', 'writing')) { foreach ($name in $names) {
        [pscustomobject]@{ load = $set[0]; action = $name; attempts = $set[1]; n = 100; visible = 99999999L; stored = 99999999L }
    } } }
    $runs = 1..5 | ForEach-Object { @{ scenario = 'idle'; smoke = $false }; @{ scenario = 'sync'; smoke = $false } }
    Assert-That (@(Get-Shortfalls (& $lines) $runs @()).Count -eq 0) 'Self-test: met targets.'
    Assert-That (@(Get-Shortfalls (& $lines) $runs[0..8] @('on battery')).Count -eq 2) 'Self-test: launches and flags.'
    foreach ($change in { $args[0].n = 99 }, { $args[0].visible = 250000000L }, { $args[0].stored = 100000000L }) {
        $summary = @(& $lines)
        & $change ($summary | Where-Object { $_.action -ceq 'undo' -and $_.attempts -ceq 'writing' })
        Assert-That (@(Get-Shortfalls $summary $runs @()).Count -eq 1) "Self-test: missed target $change."
    }
    Assert-That (@(Get-Shortfalls @() $runs @()).Count -eq 1 + 2 * ($names.Count - 2)) 'Self-test: no attempts.'
    "The reader accepts a good receipt and refuses $($spoiled.Count) spoiled ones."
}

# ---- Commands

switch ($Command) {
    'check' { Test-Script }
    'report' { Write-Report (Read-Receipts $Receipts) }
    'build' { Build-App }
    'compile' {
        Invoke-Project build @('-p:WindowsAppSDKSelfContained=false', '-t:Compile')
        Test-Binding (Join-Path $work 'artifacts/bin/Spoke.Binding/release/Spoke.Binding.dll')
        'It compiles, and the portable part of the measurement passes its checks.'
    }
    'run' {
        $folder = Get-App
        # Publishing already compiled WinUI and the binding. Test that binding without another app compile.
        if ($Smoke -and -not $App) { Test-Binding (Join-Path $folder 'Spoke.Binding.dll') }
        $build = Get-Build $folder
        $output = New-Output
        # The folders of this run in the temporary folder all start with a name that nobody else uses.
        $id = [guid]::NewGuid().ToString('N')
        try {
            Initialize-Store $folder "$id-new" $size
            $layout = $CompactProfile ? 'compact' : $size
            foreach ($launch in 1..$Launches) {
                foreach ($scenario in 'idle', 'sync') {
                    Write-Host "Launch $launch of ${Launches}, $scenario. Leave the computer alone."
                    $name = "$id-$scenario-$launch"
                    Copy-Item -LiteralPath "$stores/$id-new" -Destination "$stores/$name" -Recurse
                    Measure-Launch $folder $name $scenario $layout $build (Join-Path $output "$scenario-$launch.json")
                    Remove-Item -LiteralPath "$stores/$name" -Recurse -Force
                }
            }
        }
        finally { if (Test-Path -LiteralPath $stores) { Get-ChildItem -LiteralPath $stores -Directory -Filter "$id-*" | Remove-Item -Recurse -Force } }
        Write-Report (Read-Receipts $output) | Tee-Object -FilePath (Join-Path $output 'report.txt')
        $output
    }
    'prepare-cold' {
        $folder = Get-App
        $name = [guid]::NewGuid().ToString('N')
        Initialize-Store $folder $name $size
        [void] (New-Item -ItemType Directory -Force -Path $work)
        @{ app = $folder; build = Get-Build $folder; store = $name; size = $size; prepared = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() } |
            ConvertTo-Json | Set-Content -LiteralPath $coldPlan
        'Restart Windows, sign in, wait until the computer is at rest and run this script again with cold.'
    }
    'cold' {
        $plan = Get-Content -Raw -LiteralPath $coldPlan | ConvertFrom-Json
        # Shutting down is not enough, because Windows keeps parts of itself for the next start. Its clock then goes on as well.
        if ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - [Environment]::TickCount64 / 1000 -le $plan.prepared) { throw 'Restart Windows first.' }
        $output = New-Output
        try { Measure-Launch $plan.app $plan.store start $plan.size $plan.build (Join-Path $output 'cold.json') }
        finally { Remove-Item -LiteralPath $coldPlan, "$stores/$($plan.store)" -Recurse -Force }
        $Smoke = $plan.size -ceq 'smoke'
        Write-Report (Read-Receipts $output) | Tee-Object -FilePath (Join-Path $output 'report.txt')
        $output
    }
}
