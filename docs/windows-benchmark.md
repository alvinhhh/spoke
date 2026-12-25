# Windows benchmark

How to measure Spoke for Windows on 50,000 synthetic messages, and what the numbers mean. The mailbox, the names and the sync are those of the [core benchmark](benchmark.md).

The [Windows Server 2025 checks](https://github.com/alvinhhh/spoke/actions/runs/51755360207/job/159997865171) built the benchmark and passed its portable picture and list tests. An interactive timing run on a Windows PC is still required.

## What is timed

[`benchmark.ps1`](../native/windows/benchmark.ps1) starts the real app with its window, list, reader, binding and engine. The app sends itself keys through Windows and compares copies of the screen.

| Action | Starts with | Ends when the screen shows | Target for the p95 |
|---|---|---|---|
| `thread.*` | Enter on a row | the newest message of the open conversation | below 100 ms |
| `archive`, `archive.paged` | E on a row | the list without it, the next row in its place | below 100 ms |
| `undo`, `undo.paged` | Z | the row back in its place | below 100 ms |
| `search.*` | a complete query, as from a saved search | the first rows found | below 250 ms |
| `typed.update` | the last of six letters | the first rows found | below 250 ms |
| `list.inbox` | Esc in a search | the inbox | none |
| `start` | the request for the process | the first rows of the inbox | none |

The list has 200 rows for `.paged` and 50 otherwise. Every attempt has these times, counted from the input:

| Time | Until |
|---|---|
| `received` | the window gets the key |
| `drawn` | the first frame in which the list or the reader has the expected content in its place |
| `visible` | the end of the first copy of the screen that shows it |
| `stored` | the engine has confirmed the change |

The targets are about `visible`. For an archive and its undo, `stored` must meet the same limit.

**Looking at the screen.** The app copies the place of the result before the input, and again for every picture that Windows composes after the frame, until nothing has moved for 150 ms. The last copy is the final picture. Only what stands out from the background and was not there before counts as the result. A copy shows it when it is at least halfway from the old picture to the final one, and so are all later copies. A place that stays blank, unchanged or in motion ends the launch without a result.

**Parts.** They add up to `visible` for each attempt. Percentiles do not add up.

| Part | Contents |
|---|---|
| `received` | Windows, and a window that is still busy |
| `before` | Until the app asks the engine. Typing pauses here. |
| `queue`, `encode` | The wait for a turn and a thread, and the request as JSON |
| `engine` | Rust with the wait for its lock, by its own account |
| `bridge`, `decode` | The rest of the native call, and JSON to objects |
| `between` | From the reply to an undo until the request for the list |
| `apply` | From the last reply to the frame: state, rows, layout, rendering |
| `screen` | From the frame to the end of the first copy that shows it |

An archived row leaves before the engine answers. An archive therefore has only `received`, `apply` and `screen`.

WinUI's AutoSuggestBox coalesces edits before raising TextChanged. The app submits that event to the engine immediately. The typed search measurement includes the control’s own wait.

## Workload

One launch measures `start`, warms up for 10 rounds and then measures 120. The order is that of the Apple app: one conversation, one search, back to the inbox, one typed search, then an archive and its undo in the long list and in the one of `personal`. Each length of a conversation has 24 attempts per launch, each search 20 and everything else 120.

Before an input the app is at rest, and a random pause with a mean of 30 ms passes.

**Sync.** While an attempt runs, the engine adds 12 older messages to one account, then to the other, with 50 to 150 ms between them. After each page the window reloads its list, as it does after a real one. There is no network to wait for, so this is denser than a real sync. The sync begins after `start`.

**Checks.** The rows must be those of the fixture, in order and with their text in place. An open conversation must have the expected messages and the text of the newest one. An archive must change one conversation, and the undo must restore the list. Any difference ends the launch.

## Run

The PC needs an x64 processor, PowerShell 7, the .NET 11 SDK, Rust and a screen with room for a window of 1140 by 640 at its scaling. The 800-message smoke test can also use a 960-wide window on smaller screens. Connect the power supply, choose an English keyboard layout, turn on Do not disturb and close other programs. Then leave the computer alone. A window in front, a pointer over the app or a missed key ends the launch.

```powershell
pwsh native/windows/benchmark.ps1 run -Smoke -Launches 1   # do the steps work?
pwsh native/windows/benchmark.ps1                          # 5 idle and 5 sync launches
pwsh native/windows/benchmark.ps1 report target/windows-benchmark/receipts/<time> -RequireTargets
```

The fixed waits of ten launches alone take about 40 minutes.

### Smaller screens

The [Windows timing workflow](../.github/workflows/windows-timing.yml) runs the full 50,000-message workload in a 960 by 640 window. It runs on a standard Windows virtual desktop in a public repository. Each scenario has one launch with ten warm-up rounds and 120 measured rounds. Read the timing tables in the job log. The workflow keeps no pictures or mailboxes.

```powershell
pwsh native/windows/benchmark.ps1 run -CompactProfile -Launches 1
pwsh native/windows/benchmark.ps1 report target/windows-benchmark/receipts/<time> -CompactProfile
```

Use this run to investigate slow steps. Compare it only with other compact runs. The report distinguishes this window size, refuses mixed widths and rejects `-RequireTargets` in this mode. A release measurement still requires five launches per scenario on a physical PC with a window 1100 units wide.

| Command | Purpose |
|---|---|
| `run` | Builds, prepares the mailbox once, gives each launch a copy and reports |
| `report` | Reads receipts, or folders with receipts, again. `-Csv` writes every attempt to a new file. |
| `build` | Only builds the app, on any system. `run -App <folder>` measures it without building. |
| `compile` | Compiles the WinUI target and tests picture and list comparisons against that binding with the .NET 11 runtime on any system |
| `check` | Tests the reader of the receipts, on any system |
| `prepare-cold`, `cold` | The first start after Windows was restarted |

On Windows the engine comes from the Rust compiler of that PC. A release put together on a Mac has an engine from another compiler. To measure that one, run `build` there, copy `target/windows-benchmark/app` to the PC and use `-App`.

**Cold start.** `prepare-cold` prepares a mailbox. Restart Windows, sign in, wait until the PC is at rest and run `cold`. It refuses if Windows was not restarted. Shutting down is not enough, because Windows then keeps a part of itself for the next start. Each restart gives one value. Windows may still have loaded some files ahead.

## When a run counts

The reader refuses a receipt with a missing attempt, a wrong order, a contradiction in its times, a debug build, a window that changed or a failure. `-RequireTargets` also fails unless all of this holds:

- At least five launches idle and five with a sync, with the full mailbox, one build and one computer.
- At least 100 attempts of each action idle, during a sync, and among those that met a page being written. Use more `-Launches` if the last group is too small.
- Every p95 is below its limit in each of these groups.
- The computer was not on battery, saving power, used remotely, under a debugger, emulating x64 or a virtual machine. Animations were on, and other programs used at most 20% of the processor.

Whether an attempt met a page comes from `commitStartNs` and `commitEndNs` of the engine. They must be on the clock of the app, which is `QueryPerformanceCounter`. An engine that reports 0 leaves this unknown, and `-RequireTargets` fails. The [Rust timer](../crates/core/src/benchmark.rs) converts the same Windows performance counter to nanoseconds.

A percentile is the value at rank ⌈95 × n / 100⌉, without interpolation. Warm-ups are only in the CSV file.

## Isolation

- All code is inside `#if SPOKE_BENCHMARK`. Only the script sets it. The program is called `SpokeBenchmark.exe`, which the package check refuses. App and engine are built in folders of their own.
- The app takes no path, only a name. It uses `%TEMP%\SpokeBenchmark\<name>` and opens only a mailbox that it filled with synthetic mail itself. It never looks at the folder of the ordinary app, which can stay installed.
- It has no client IDs and only sample accounts, so it never signs in or syncs. Nothing in a run uses the network. Windows protects the random key of the synthetic mailbox as it does for the ordinary app.
- A receipt names the model, processor, graphics and Windows version, never the computer or the person. Pictures show only the middle of the window with synthetic mail.
- The script deletes the mailboxes it made. If it is stopped by force, delete `%TEMP%\SpokeBenchmark` by hand.

## Results

`target/windows-benchmark/receipts/<time>` has these files for each launch. `cargo clean` deletes them.

| File | Contents |
|---|---|
| `idle-1.json` | Every attempt with its times and engine calls, the sync pages, memory, and the computer before and after |
| `idle-1.zip` | One picture for each action: before, the first copy that shows the result, and the final one. Look at these first. |
| `report.txt` | The tables, for all launches together |

Times ending in `Ns` are nanoseconds on the performance counter, except the durations `engineNs`, `waitNs` and `holdNs`. `hiddenNs` is the start of the last copy without the result, or the frame if there is none. The true moment lies between `hiddenNs` and `visibleNs`.

**Memory** is the working set after the start, after the warm-up and at the end, its peak, the private memory and the managed heap. It includes the measurement. `MB to measure` is what its pictures hold.

`returned` marks an archive whose row was in the list again for a moment. From its code, a page of the sync could cause that if it reloads the list before the change is stored.

## Limits

- A copy shows what Windows composed. The display adds its own delay.
- Copying takes time, and `visible` counts until its end. It is an upper bound.
- Keys start in the app's process, not at a keyboard. `search.*` starts with a message to the window and not with a key.
- The measurement shares the processor with the app. One core is busy for up to 17 ms before an input, and the app compares its rows with the fixture after each frame until they fit.
- The mailbox grows by 12 messages with each page of the sync.
- `start` follows a fresh copy of the mailbox, so its files are cached. Only `cold` avoids that.
- Each run uses one window size with a single-line list and the reading pane closed.
- There is no provider. An archive is stored, not sent.
