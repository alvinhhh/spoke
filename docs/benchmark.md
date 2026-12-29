# Benchmark

Use these steps to measure Spoke on 50,000 synthetic messages. Each run produces files with its host, build and timing samples. [Measurements and remaining checks](verification.md#performance) are tracked separately.

## What is timed

| Layer | Starts with | Ends with | Measured by |
|---|---|---|---|
| `direct` | a typed request to `Engine::run` | its JSON value | `spoke-bench` |
| `bridge` | a request value in the caller | decoded typed values and a freed response | `spoke-bench` |
| visible estimate | scheduled synthetic input | display-link target after the result marker draws | the [instrumented app](#visible-time) |

`direct` is the engine alone: its lock, the encrypted store and search. `bridge` adds the [C interface](bindings.md) as an app uses it. It encodes the request, calls `spoke_call`, decodes the response and frees it. Rust's JSON code stands in for the decoder of Swift, Kotlin or C#. The library reports the engine's part of every bridge request as `engineNs`, so the cost of the interface is known for each sample.

The targets are in visible time. The p95 is below 100 ms for opening a cached conversation and for the result of an action, and below 250 ms for the first local search results, both idle and during sync. `spoke-bench` shows how much of a target the engine uses. It cannot show that a target is met.

The [Apple benchmark](#visible-time), [Android instrumentation](android-benchmark.md) and [Windows benchmark](windows-benchmark.md) use different frame signals. Compare a platform to its own earlier runs on the same hardware. A compile check or an emulator run does not establish a physical device's latency.

## Commands

```sh
cargo build --release --locked -p spoke-bench
target/release/spoke-bench run
```

Close other programs first and connect the power supply. The pauses between requests alone take 12 minutes.

| Command | Purpose |
|---|---|
| `run` | The benchmark. Writes receipts and prints the report. |
| `smoke` | The same steps on a small mailbox. Checks the runner, measures nothing useful. |
| `ids` | Accounts, conversations, searches and counts of the fixture. `--json` adds every expected result. |
| `report --out DIR` | Prints the report of earlier receipts. |

`spoke-bench help` lists the options. The mail stores go to a new temporary directory and are removed at the end. Receipts stay in `target/benchmark/receipts/<time>`. `cargo clean` deletes them, so copy those you want to keep. A directory given with `--dir` or `--out` must be new or empty. The runner never overwrites a file and removes only what it created. An interrupted run leaves its mail stores in the directory it printed at the start.

## Download concurrency

Run `cargo run --offline --locked --release -p spoke-sync --example downloads` to compare one and two concurrent message reads. The fixture delays each of 24 body requests by 20 ms and checks the resulting order, content and cursor. It uses no network or account.

On an M2 MacBook Air, the median of five runs at [9ae68a9b](https://github.com/alvinhhh/spoke/tree/9ae68a9b18ee84df61122c683d4a64a327556400) was 637 ms with one Gmail read at a time and 327 ms with two. For Microsoft Graph it was 625 ms and 323 ms. The comparison measures one synthetic page. Live throughput also depends on provider quotas, message sizes and connection speed.

## Workload

A run imports the fixture once, through the code that commits a sync page. Four kinds of cell follow: `direct` and `bridge`, each idle and during backfill. Every cell has its own process and its own copy of the store. It runs each operation five times to warm up and then 100 times in one random order. Three rounds repeat all cells, and each round starts with a different kind.

| Operation | Request |
|---|---|
| `list.inbox`, `list.deep` | 60 rows of the unified inbox, from the top and after 600 rows |
| `thread.single`, `.typical`, `.medium`, `.long`, `.longest` | A conversation of 1, 4, 12, 40 or 120 messages |
| `thread.recent`, `thread.random` | One of the 200 newest in the inbox, or one of 2,000 of any age |
| `archive`, `undo` | One conversation, and then its undo |
| `feedback.archive`, `feedback.undo` | The same action and the new first page, which an app needs to redraw |
| `star`, `read` | Set and clear on one conversation |
| `changes` | The change feed after an action |
| `search.*` | The first 60 rows of 17 searches: words, phrases, prefixes, fields and filters |

**Backfill.** A second thread applies older mail through the same engine, in pages of 12, to one account and then the other. It pauses 50 to 150 ms after each page. The apps wait longer, for the network and between rounds. The runner is denser on purpose, so that p95 includes requests that wait for a page.

**Pauses.** The runner waits before each request for a random time with an exponential distribution and a mean of 20 ms. Requests sent back to back would meet each page once, however long it holds the lock, and p95 would look too good. The report compares the time the lock was held with the share of requests that met it. The two must be close.

**Cold starts.** Ten new processes open the store through the C interface with its files in the file cache, and ten without. Each lists the inbox, opens a conversation and searches. The time to the first page starts when the parent asks for the process.

**Checks.** Every response is compared, outside the timed interval, with results computed from the generator alone: rows and their order, message identifiers, body sizes and the change feed. After each cell the store is reopened, and the number of messages and the state of every conversation must match. The run also checks that the files are encrypted and refuse a wrong key. Any mismatch ends the run without a receipt.

## When a run counts

A receipt has `"benchmark": true` only if nothing below was found. `run` refuses to start otherwise. With `--force` it measures anyway, and the report starts with **Not a benchmark** and the reasons.

- The build is not a release build, changes the release profile or uses `RUSTFLAGS`.
- The sources changed after the program was built.
- The workload is not the standard one. More rounds, samples or cold starts are fine.
- The host is on battery, in low-power mode or under thermal pressure.
- The load average is above half the number of processors.
- The mail stores are on a file system in memory.

The state of the host is checked again before and after every cell. What a platform does not reveal is listed as not checked, such as thermal pressure outside macOS or the load average on Windows.

Compare two receipts only if they have the same host, workload and fixture digests. Repeat the run after each optimization.

## Visible time

The macOS and iOS benchmark builds run the native views against two synthetic accounts. They do not sign in, contact a mail provider or call an AI service. Keep the window foreground, unobscured and at a fixed size. Record the power source, display mode and hardware with the receipts.

### Build and run

On GitHub, run [Mac mailbox timing](https://github.com/alvinhhh/spoke/actions/workflows/macos-timing.yml) to use a hosted Mac. The job seeds 50,000 messages, runs the native window once at rest and once during sync, then saves both JSON reports and the per-trial CSV for seven days. Launch Services opens the app and waits for it to quit between runs. If the window cannot become active, the job saves the failure report and stops. Compare the two runs on the same host. One pair is too small for the release thresholds below.

To measure on your own Mac, keep the benchmark window in front for each run.

```sh
SPOKE_BENCHMARK=1 scripts/build-rust.sh macos
SPOKE_BENCHMARK=1 scripts/build-apple.sh macos Release
app=target/apple-benchmark-Release/Build/Products/Release/Spoke.app/Contents/MacOS/Spoke
"$app"                     # first launch of a new build seeds the store
"$app"                     # idle
"$app" --benchmark-sync    # synthetic background backfill
```

For iOS, substitute `ios` or `simulator` in both build commands. The device build is unsigned. Sign and install it before measuring on hardware. Use the same launch arguments, collect stdout and copy the JSON files out of the benchmark app's cache. Stop and relaunch after seeding and between runs on iOS. Simulator results are diagnostic only.

The benchmark uses separate build directories and the bundle ID `org.spoke.benchmark`. The first launch for each build, fixture and message count prints `SPOKE_SEEDED` without taking measurements. Subsequent launches copy the store to a fresh directory, remove that copy after writing the receipt and print `SPOKE_RUN` with the JSON path. A failure prints `SPOKE_FAILED` and exits nonzero. Retain failed receipts for diagnosis. The cached stores and receipts live in `org.spoke.benchmark/v2` under the platform's caches directory. The fixture hash includes the generator, benchmark import code, store schema and mail implementation. The build hash includes the linked library, Swift sources, project specification and app plist.

Use `--benchmark-smoke` for a separate 800-message store, two warm-up rounds and three measured rounds. Smoke uses two queries and skips the 200-row actions. Its timing cannot qualify a release.

### Apple workload

One launch records a single `storeToInbox`, ten warm-up rounds (negative trial numbers), then 120 measured rounds. Every control thread in both accounts and every query occurs during warm-up. Warm-up includes auto-opened content and repeated queries, so it cannot establish cold-cache performance.

| Sample | Work and completion marker |
|---|---|
| `storeToInbox` | From just before opening the copied store through account setup and the first unified row. In sync mode backfill begins with the list request, after setup. |
| `thread.*` | Open a different selection and draw the latest message. Each size has 24 measured samples per launch. |
| `search.*` | Submit one of six complete queries and draw the first matching row. Each query has 20 measured samples. |
| `list.inbox` | Clear search and draw the first unified inbox row. |
| `typed.update` | Enter prefixes at 35 ms intervals, leaving earlier work in flight. Measure from the scheduled final key to the first matching row. |
| `archive.paged`, `undo.paged` | Refresh 200 unified rows after paging. Draw the new notice with the archived key absent from the model, then draw the restored row on undo. |
| `archive`, `undo` | Same actions with a 60-row reload in the personal inbox. |

The archive marker observes the notice and the model's row set. It cannot independently establish the appearance of every list pixel. The runner checks the receipt chain and restored row order, control thread identity and length, and first-page count, pagination and ordered thread IDs against the fixture. To regenerate the page checks, use `spoke-bench ids --json` or `ids --json --per-account 400` and hash each page's first 60 thread IDs in order with FNV-1a 64, appending a newline to each ID. Idle trials let earlier reads and writes drain before scheduling the next input. Sync adds 12 older messages per page, alternates accounts, applies changes and sleeps 50–150 ms. There is no provider latency.

### Read the estimates

```sh
python3 tools/benchmark-report.py --smoke idle-smoke.json sync-smoke.json
python3 tools/benchmark-report.py --trials samples.csv idle-*.json sync-*.json
python3 tools/benchmark-report.py --require-targets idle-*.json sync-*.json
python3 -B native/apple/MailTests/test_benchmark_report.py
```

The reader accepts complete schema 2 receipts with matching build, fixture, workload, OS, hardware and window settings. Keep each build in its own report. It prints peak process RSS and app-entry time including the store copy for each launch. `appStartNs` starts inside the app, after process creation. The store is freshly copied and may be in the file cache. Neither time measures a power-on cold start.

Each row gives the nearest-rank p95 for one operation, scenario and subset. Warm-ups are in the CSV only. `all` covers every measured input. Sync adds three views of the same trials. `toTarget` intersects a Rust commit at any time from scheduled input to estimated presentation. `toDraw` intersects a commit before the marker draws. `atInput` starts inside a commit. Intervals include the start and exclude the end. Overlap can occur without the UI waiting for the lock. Longer samples have more opportunity to overlap, so keep the all-input distribution alongside those subsets. An empty subset has count zero and no percentile.

The optional `--require-targets` check requires at least five full launches per scenario, at least 100 samples per timed operation in `all` and in sync `toDraw`, and no reported host flags. Collect more launches if overlap is sparse. The strict limits are 100 ms for each thread size and action, and 250 ms for each search including typed input. Startup and inbox reload have no target. A successful check qualifies only the estimates. The receipt cannot verify power connection, all build flags, continuous host conditions or physical presentation. Check the input, marker and display callback signposts against the Display track in Instruments when profiling.

### Verifying the first result

During a typed search the old list can remain on screen until the replacement arrives. The visibility marker carries the query that produced its rows. It must match the requested prefix and the timed list call for that prefix. A missing timing or an unmatched query invalidates the attempt. The runner stops instead of assigning a new keystroke the time of an older frame. Two iPhone simulator warmups on 26 December caught this during list replacement. The corrected marker completed both workloads with 1,041 observations each.

### Apple receipt fields

All raw times are nanoseconds. `startNs` is absolute uptime. `dispatchNs`, `drawNs`, `callbackNs` and `visibleNs` are offsets from that start. Ordinary inputs use a scheduled wake with a mean exponential pause of 30 ms, so main-thread delay counts. The event is a call into the app, without physical input or OS event delivery. On Mac and iOS hardware the one-point marker uses the first future [display-link target](https://developer.apple.com/documentation/quartzcore/cadisplaylink/targettimestamp) after drawing. On iOS the marker must also be in the foreground window, visible through its ancestors and inside the clipping region of the presentation layers. The simulator can deliver every callback after its target. Its `simulatorPresentation` endpoint uses the later of callback time and the predicted target. The report prints how often the callback was at or past the target. `predictedNs` preserves the original target in absolute uptime. Keep simulator results separate from physical measurements. `refreshNs` is the link's target minus its timestamp. The target predicts presentation and cannot prove the frame reached the screen.

| Report column | Interval |
|---|---|
| dispatch | Scheduled input to action dispatch. For startup this includes opening the store and account setup. |
| beforeCall | Dispatch to the first required request, including any search debounce. |
| queued, engine, binding | Worker queue wait, Rust engine execution, and remaining worker time through reply decoding. Binding includes JSON and bridge overhead. Cleanup after decoding is outside this interval. |
| betweenCalls | Time between a completed write and its list request. |
| replyToDraw | Last required reply to marker draw, including main-actor scheduling, model updates and view work. This is an upper bound on that portion of rendering. |
| drawToTarget | Marker draw to predicted presentation. |

For thread opens, the CSV splits `replyToDrawNs` into the wait for the main actor (`replyToMainNs`), time applying the response (`applyThreadNs`) and time from that update to marker draw (`appliedToDrawNs`). On iOS, `pushStartNs` measures from input to the start of navigation. `pushReaderNs` measures the synchronous call to push the reader. It can overlap the engine request when the reader opens with a loading view. Count it separately.

The CSV splits the last interval into `drawToCallbackNs` and `callbackToTargetNs`. The optional `display` record uses absolute uptime. It records when display-link creation began, when registration finished and any callbacks rejected for an invalid or expired target. `firstCallbackWaitNs` starts after registration.

On iOS, `firstCheckWaitNs` measures from registration to the first visibility check. `visibilityWaitNs` runs from that check until the first callback that passes it, including the cost of checking visibility. `hiddenCallbacks` counts the callbacks that failed the visibility check.

On Mac, `drawToWaitNs` is blank if the main run loop never reached its pre-sleep observer before the first callback. Older traces without `runLoop` observed waits through the first accepted callback. These observations overlap. They don’t change the score or establish when pixels appeared.

From registration to the first callback, even if the callback was late, `runLoopWaitNs` sums completed waits between the main loop’s before-wait and after-wait observers. `runLoopWakeCount` counts those pairs. `mainThreadCpuNs` measures CPU time on the main thread over the same interval. A zero means the clock or observers recorded zero. A blank means the measurement was unavailable. Scheduling delays and blocking can leave wall time unaccounted for.

Phase percentiles cannot be added. Use the CSV to inspect individual samples. Raw `calls` includes successful completions in the input-to-draw window, with absolute `beginNs` and `endNs`. `own` identifies inherited task context. The reader selects only the required call sequence, excluding auto-open reads and background work. Canceled and unfinished requests have no decoded phase breakdown. The `backfill` array records absolute page start and end, actual row-count change, cursor, total lock wait and hold, and absolute `commitStartNs` and `commitEndNs` around the Rust page commit while holding the lock. The CSV lists intersecting commit intervals and their overlap duration for every trial.

## Fixture

[`crates/mail-fixture`](../crates/mail-fixture/src/lib.rs) generates the mail. It is a pure function of the account, the index and the anchor date, so every platform gets the same bytes.

- Two sample accounts with 25,000 messages each: `work` (Graph) and `personal` (Gmail). Index 0 is the oldest message of the newest conversation, and higher indices are older mail. Indices from 25,000 are the backfill.
- No message is newer than the anchor, 2026-12-24 00:00 UTC.
- Message identifiers are `<account>-m<index>` and conversations are `<account>-t<ordinal>`, both with six digits. Ordinal 0 is the newest.
- Conversations 0 to 4 of each account have 4, 1, 12, 40 and 120 messages. No archive or undo touches them.
- `zephyrline` is in seven messages of each account and `obsidianlark` in one message of `work`. The backfill contains neither.

The digest covers every field of every message. A different digest means different mail, and older receipts no longer compare.

| Account | Conversations | In the inbox | Longest | Digest |
|---|---|---|---|---|
| `work` | 7,876 | 901 | 120 | `a2ed32e3c7c6b851` |
| `personal` | 13,523 | 1,726 | 120 | `5bce6a102c49ce2e` |

The library accepts `benchmarkSeed` and `benchmarkBackfill` only when it is built with the `benchmark` feature, which `spoke-bench` enables. Build the library of an app with `-p spoke-bridge`. A build of the whole workspace enables the feature everywhere.

## Receipts

`spoke-bench` writes these files.

| File | Contents |
|---|---|
| `receipt.json` | Host, compiler, profile, source digest, workload, problems, unchecked conditions and cold starts. Written last: a directory without it is an unfinished run. |
| `fixture.json` | Every expected result |
| `cell-r<round>-<layer>-<load>.json` | One cell: raw samples, sync pages, memory, processor time, disk traffic and the state of the host |
| `report.md` | The tables |

Samples are lists in nanoseconds, one entry per request: `at` (start within the cell), `total`, `engine`, `encode`, `call`, `decode`, `free`, `cpu`, and `bytes` for the size of the response. Pages have `end`, `total`, `wait` and `hold`, where the last two are the time spent waiting for the engine's lock and holding it.

A percentile is the sample at rank ⌈q × n⌉ of all rounds together, without interpolation. The report also gives the lowest and highest p95 of a single round. A value that the platform cannot supply is empty in the receipt and **not measured** in the report. It is never zero.

## Limits

- `spoke-bench` measures no visible time. Rendering, the queues of the app and its own decoder are only in the visible numbers, which the native benchmarks measure separately.
- There is no network and no parsing of provider responses. Pages arrive as finished messages.
- The accounts are samples. An edit is recorded as done instead of waiting for delivery to a provider.
- One thread sends requests, so requests of an app that overlap each other are not covered.
- A cold start is a new process, not a restarted computer. The program's own code stays cached. Windows offers no way to empty the file cache, so it has only warm starts.
- Memory is that of the measuring process and includes the expected results and the samples. It is the physical footprint on macOS, the resident set on Linux and the working set on Windows.
- On macOS requests run at user-initiated priority and backfill at utility, as in the app. Elsewhere both run at the default priority.
