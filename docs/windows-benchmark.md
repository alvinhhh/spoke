# Windows benchmark

How to measure Spoke for Windows on 50,000 synthetic messages, and what the numbers mean. The mailbox, the names and the sync are those of the [core benchmark](benchmark.md).

The warm-up reuses the same row for a search result, an ordinary message and the result again. It checks that the latest preview appears above the earlier match, uses the list style and clears when the row changes. A missing or misplaced preview fails the run.

A failure before the timing report is written can leave a diagnostic in the temporary benchmark folder. The runner prints the exception type, code and local method names. It omits the exception message and arguments. A launch without a report fails even if the process returns zero.

## Windows desktop runs

The table shows the slowest p95 upper bound in each category, in milliseconds. Each hosted Windows run used 50,000 synthetic messages in a 960 × 670 window. The upper bound includes copying the screen. A value above the target calls for a closer look at the lower bound and a test on physical hardware.

| Build | Background sync | Open thread | Done | Undo | Search | Type to search |
|---|---|---:|---:|---:|---:|---:|
| [59e928c4](https://github.com/alvinhhh/spoke/actions/runs/52430013109/job/162186834981) | idle | 94.9 | 91.2 | 79.4 | 141.0 | 155.3 |
| [59e928c4](https://github.com/alvinhhh/spoke/actions/runs/52430013109/job/162186834981) | sync | 99.5 | 92.7 | 88.1 | 133.1 | 165.7 |
| [c08b3804](https://github.com/alvinhhh/spoke/actions/runs/52357295664/job/161939964274) | idle | 111.9 | 95.5 | 91.2 | 108.9 | 154.4 |
| [c08b3804](https://github.com/alvinhhh/spoke/actions/runs/52357295664/job/161939964274) | sync | 117.7 | 101.0 | 99.2 | 145.2 | 169.7 |
| [248fa6e9](https://github.com/alvinhhh/spoke/actions/runs/52340988698/job/161883978239) | idle | 111.5 | 93.2 | 85.8 | 122.7 | 160.1 |
| [248fa6e9](https://github.com/alvinhhh/spoke/actions/runs/52340988698/job/161883978239) | sync | 112.1 | 97.3 | 95.8 | 124.3 | 166.8 |
| [3d9070a5](https://github.com/alvinhhh/spoke/actions/runs/52330441058/job/161847836077) | idle | 97.4 | 91.3 | 83.2 | 127.9 | 153.6 |
| [3d9070a5](https://github.com/alvinhhh/spoke/actions/runs/52330441058/job/161847836077) | sync | 113.1 | 93.2 | 83.4 | 135.7 | 171.6 |
| [1795a57b](https://github.com/alvinhhh/spoke/actions/runs/52317114472/job/161802465536) | idle | 125.0 | 96.2 | 89.1 | 148.6 | 166.9 |
| [1795a57b](https://github.com/alvinhhh/spoke/actions/runs/52317114472/job/161802465536) | sync | 123.1 | 104.5 | 92.9 | 169.6 | 170.7 |
| [d1b2ed5c](https://github.com/alvinhhh/spoke/actions/runs/52305432576/job/161762468709) | idle | 100.4 | 93.0 | 86.3 | 125.7 | 152.4 |
| [d1b2ed5c](https://github.com/alvinhhh/spoke/actions/runs/52305432576/job/161762468709) | sync | 129.1 | 91.8 | 86.5 | 141.7 | 166.2 |
| [d760b370](https://github.com/alvinhhh/spoke/actions/runs/52262894286/job/161620865276) | idle | 102.2 | 107.2 | 92.3 | 119.1 | 157.0 |
| [d760b370](https://github.com/alvinhhh/spoke/actions/runs/52262894286/job/161620865276) | sync | 117.2 | 101.9 | 97.0 | 126.1 | 165.7 |
| [881a8789](https://github.com/alvinhhh/spoke/actions/runs/52247876859/job/161572054240) | idle | 101.1 | 93.2 | 84.2 | 121.9 | 149.5 |
| [881a8789](https://github.com/alvinhhh/spoke/actions/runs/52247876859/job/161572054240) | sync | 103.0 | 87.1 | 81.0 | 126.2 | 157.1 |
| [c444409b](https://github.com/alvinhhh/spoke/actions/runs/52242620039/job/161555363806) | idle | 93.6 | 91.6 | 77.5 | 114.1 | 138.6 |
| [c444409b](https://github.com/alvinhhh/spoke/actions/runs/52242620039/job/161555363806) | sync | 103.2 | 92.4 | 80.3 | 131.4 | 156.9 |
| [5e51053d](https://github.com/alvinhhh/spoke/actions/runs/52224160187/job/161502057558) | idle | 97.9 | 94.1 | 82.9 | 119.4 | 149.4 |
| [5e51053d](https://github.com/alvinhhh/spoke/actions/runs/52224160187/job/161502057558) | sync | 121.1 | 91.4 | 88.4 | 137.8 | 163.2 |
| [06a163a1](https://github.com/alvinhhh/spoke/actions/runs/52219091151/job/161490122448) | idle | 111.5 | 92.7 | 83.6 | 163.9 | 150.0 |
| [06a163a1](https://github.com/alvinhhh/spoke/actions/runs/52219091151/job/161490122448) | sync | 100.2 | 91.3 | 85.1 | 158.2 | 152.6 |

Done archives a conversation. The table covers actions on the first page and later pages. On d760b370, opening a typical thread during sync took 36.3–117.2 ms at p95. Moving a conversation on a later page to Done took 25.4–101.9 ms. Both intervals include the 100 ms target. Undo restored all 120 conversations on each page in each run.

The run on 59e928c4 used build `e4693e1b` and fixture `547b8cb4` on a Windows Server 2025 VM with four logical AMD EPYC 7763 processors, 16 GB of memory and a 64 Hz Hyper-V display at 100% scale. The first inbox appeared after 2,054.9 ms on the idle launch and 1,341.7 ms on the second launch, with 3,020 pages of background sync. Peak process memory was 237 MB and 285 MB respectively. Each workload ran once with animations off.

During sync, the medium thread came closest to the 100 ms target at 25.2–99.5 ms. The first and later pages each restored all 120 rows on Undo. At p95, the row appeared within 88.1 ms. Confirming the write, reloading the page and waiting for the window to settle took up to 340.8 ms at p95.

## Previous compact runs

The [26 December run on d92e1955](https://github.com/alvinhhh/spoke/actions/runs/52069543088/job/161000950392) met the screen targets in each full group. It also measured how long an open spent waiting, preparing the body and rendering. Writing changes to disk took longer than showing them, especially during sync.

In the [26 December run on d4cd2141](https://github.com/alvinhhh/spoke/actions/runs/52052668238/job/160947153921), typed and submitted search stayed under 250 ms. The screen measurements could not establish a sub-100 ms p95 for every cached open and Archive. A [previous run on 84e134b1](https://github.com/alvinhhh/spoke/actions/runs/52049193610/job/160937120598) put every full group below its target. All three used the same 50,000-message fixture (`b380f29e`) on different virtual machines.

Each column gives p95 in milliseconds from input to the end of the first screen copy showing the result. That is an upper bound on presentation time. Each mode had one launch, with 24 measured attempts per thread size, 120 each for Archive and Undo at each list size, 20 per submitted query and 120 for typed search.

| Operation | d92e1955 idle | d92e1955 sync | d4cd2141 idle | d4cd2141 sync | 84e134b1 idle | 84e134b1 sync |
|---|---:|---:|---:|---:|---:|---:|
| Cached open, single message | 81.0 | 75.9 | 91.4 | 89.5 | 80.2 | 80.0 |
| Cached open, typical thread | 77.6 | 90.4 | 91.5 | 125.3 | 78.1 | 96.9 |
| Cached open, medium thread | 78.7 | 75.2 | 99.6 | 93.9 | 83.1 | 71.4 |
| Cached open, long thread | 82.3 | 91.2 | 93.1 | 99.1 | 78.1 | 86.3 |
| Cached open, 120 messages | 84.4 | 87.8 | 96.8 | 101.3 | 84.6 | 95.9 |
| Archive, 50 loaded rows | 78.0 | 79.9 | 94.6 | 95.2 | 82.5 | 83.5 |
| Archive, 200 loaded rows | 87.5 | 89.0 | 102.6 | 105.5 | 89.7 | 89.3 |
| Undo, 50 loaded rows | 73.0 | 72.9 | 89.8 | 93.1 | 65.1 | 78.6 |
| Undo, 200 loaded rows | 75.3 | 83.3 | 87.0 | 90.7 | 79.4 | 79.5 |
| Slowest submitted search | 108.2 | 125.0 | 128.2 | 120.4 | 111.5 | 119.2 |
| Typed search | 144.6 | 149.8 | 156.7 | 164.3 | 143.5 | 150.2 |

All three Windows Server 2025 runners reported OS build `10.0.26100.34034`, four logical processors, 16 GB RAM and Hyper-V Video. Each used a 960 × 670 window at 100% and 64 Hz with animations off, mailboxes visible and the contact pane closed. Startup runs followed a fixture copy without a reboot.

| Build and CPU | First inbox, idle / sync | Peak working set, idle / sync | Matching capture p95 across 1,920 attempts |
|---|---:|---:|---:|
| `d0085664`, EPYC 9V74 | 962 / 902 ms | 242 / 285 MB | 46.4 ms |
| `67c495b5`, EPYC 9V45 | 880 / 757 ms | 245 / 280 MB | 59.8 ms |
| `abc0880b`, EPYC 9V74 | 1,569 / 1,094 ms | 244 / 278 MB | 46.3 ms |

On d92e1955 the slowest group of opens during sync was the long thread. At p95 it spent 0.1 ms in the queue, 0.5 ms decoding the result, under 0.1 ms preparing the body, 3.1 ms returning to the UI, 22.4 ms rendering and 57.6 ms from submission through the matching screen copy. This fixture exercises the plain text path. It gives no estimate for rendering complex HTML. The three runs used different VMs and cannot isolate the effect of a code change.

On the 9V45, the p95 bounds for opening a typical thread during sync were 52.4–125.3 ms. The engine took 0.4 ms at p95, the app applied the change in 35.3 ms and the screen measurement took 87.0 ms. Those percentiles can come from different attempts. Subtracting the capture time would give an unreliable estimate. A physical Windows PC is still needed.

| Input to durable change, p95 in ms | d92e1955 idle | d92e1955 sync | d4cd2141 idle | d4cd2141 sync | 84e134b1 idle | 84e134b1 sync |
|---|---:|---:|---:|---:|---:|---:|
| Archive, 50 loaded rows | 107.0 | 171.4 | 11.4 | 53.2 | 22.4 | 33.5 |
| Archive, 200 loaded rows | 61.7 | 266.7 | 13.2 | 34.1 | 40.6 | 63.1 |
| Undo, 50 loaded rows | 51.9 | 175.5 | 9.2 | 31.6 | 18.3 | 39.9 |
| Undo, 200 loaded rows | 85.4 | 216.6 | 14.4 | 38.8 | 13.7 | 31.3 |

On d92e1955, the 2,664 backfill commits took 185.5 ms at p95 and 728.5 ms at most. Of the 120 paged Archive attempts, 51 overlapped a sync write. In this subset, p95 to visible feedback was 88.8 ms and p95 to durable storage was 329.7 ms. Neither feedback nor local persistence confirms a provider update.

On d4cd2141 and 84e134b1 all full groups reached storage within 100 ms at p95. In the smaller group of paged Archive attempts that overlapped a sync write, storage took 169.7 ms at p95 on the 9V45 (18 attempts) and 167.7 ms on the 9V74 (19 attempts). The 9V45 committed 3,268 backfill pages at 42.5 ms p95, with a maximum of 541.7 ms.

### Earlier storage delays

The [run on 89a93d31](https://github.com/alvinhhh/spoke/actions/runs/52032964728/job/160883583473) used fixture `ef9ec1d1` on an EPYC 9V74. All full groups met the screen targets, but during sync it took up to 177.8 ms at p95 to persist an archive and 112.5 ms to persist an undo. Its 2,915 backfill page writes took 86.7 ms at p95 and 1,233.9 ms at most.

### Previous cached-open baseline

The [26 December run on 6dbe1f96](https://github.com/alvinhhh/spoke/actions/runs/52019151229/job/160839159107), before removing repeated message encoding and decoding, used the same fixture on an Intel Xeon Platinum 8573C VM. Its 120-message opens had p95 upper bounds of 110.5 ms idle and 127.9 ms during sync; the latter had bounds of 76.5–127.9 ms, leaving the 100 ms threshold unresolved. The [preceding AMD EPYC 7763 run](https://github.com/alvinhhh/spoke/actions/runs/52014165179/job/160823222669) recorded 103.4 and 106.3 ms. Different runners prevent attributing the timing differences to code changes alone.

### Earlier Windows run

The [26 December run on b4ee06f](https://github.com/alvinhhh/spoke/actions/runs/51982030681/job/160724398434) measured the first screen copy containing the result in a 960 × 670 window at 100% and 64 Hz. The virtual machine ran Windows Server 2025 on four logical AMD EPYC 9V74 processors with 16 GB RAM and Hyper-V Video. Windows animations were off. Build `a084c56f`, fixture `842f6e55`, 50,000 messages, no network.

| Operation | Idle p95 (ms) | Sync p95 (ms) |
|---|---:|---:|
| Cached open, 120 messages | 102.8 | 101.9 |
| Slowest other open | 82.5 | 83.5 |
| Archive, 50 loaded rows | 88.6 | 91.3 |
| Archive, 200 loaded rows | 90.4 | 93.5 |
| Undo, 50 loaded rows | 71.5 | 80.7 |
| Undo, 200 loaded rows | 75.5 | 82.0 |
| Slowest submitted search | 118.5 | 127.0 |
| Typed search | 148.8 | 150.7 |
| Durable Archive, 200 loaded rows | 56.7 | 251.8 |
| Durable Undo, 200 loaded rows | 53.4 | 92.9 |

The first inbox took 1,849.6 ms idle and 814.9 ms with sync. Peak working sets were 240 and 261 MB. In the 120-message group, the 23rd of 24 opens exceeded the 100 ms target in both modes. During sync, 17 opens still lacked a visible result in the first screen copy. The screen copy showing the result took 45.3 ms at p95. This upper bound includes capture. A physical Windows PC is still needed for input and display checks.

Earlier hosted runs of the same workload show the variation across machines. The slowest group of cached opens during sync took [96.3 ms](https://github.com/alvinhhh/spoke/actions/runs/51971286859/job/160686560666), [101.7 ms](https://github.com/alvinhhh/spoke/actions/runs/51975329931/job/160699293039) and [86.6 ms](https://github.com/alvinhhh/spoke/actions/runs/51977897500/job/160712162124). These separate runs cannot isolate the effects of changes to the reader.

A row can leave the list before the local write finishes. For Archive with 200 loaded rows, the p95 wait for the engine lock was 238.3 ms during sync. The 2,795 backfill pages held the lock for 146.9 ms at p95. Of those, 61 commits reached the automatic checkpoint threshold with all frames copied. These took 876.7 ms at p95, compared with 104.3 ms for the others. The slow writes warrant further testing even where visible feedback met the target.

## Archive during backfill

The [26 December profile of a16194c](https://github.com/alvinhhh/spoke/actions/runs/51956290861/job/160639280672) ran the complete 50,000-message workload once per mode in the compact window. Windows Server 2025 reported an AMD EPYC 9V45 with four logical processors, 16 GB of memory and 64 Hz Hyper-V Video. The 960 × 670 window used 100% scaling and animations were off. The release build ID began with `f6bc6b0c` and the fixture ID with `41ebb82c`. This run records timing on a hosted VM. Release qualification still needs repeated runs on a physical display.

| Operation | Idle p95 (ms) | Sync p95 (ms) |
|---|---:|---:|
| Slowest group of cached thread opens | 98.4 | 106.7 |
| Archive, 50 loaded rows | 104.1 | 108.3 |
| Archive, 200 loaded rows | 105.5 | 108.3 |
| Undo, 50 loaded rows | 83.2 | 96.1 |
| Undo, 200 loaded rows | 92.0 | 101.1 |
| Slowest submitted search | 113.1 | 124.8 |
| Typed search | 152.8 | 160.4 |
| Durable Archive, 200 loaded rows | 16.0 | 133.2 |
| Durable Undo, 200 loaded rows | 11.9 | 34.6 |

Time to first inbox was 1,645.1 ms idle and 684.2 ms with sync. Peak working sets were 234 and 261 MB. Screen measurements include the cost of observing the frame. During sync, 109 of 120 Archive attempts at 200 rows needed more than one screen copy. The last miss and the first hit put the p95 between 29.9 and 108.3 ms. These observations cannot establish that the 100 ms limit was met. Both kinds of search met 250 ms.

A separate measurement covers the write that makes Archive survive a restart. During sync the p95 wait for the engine lock was 123.8 ms for the 200-row case. Over 3,222 sync pages the lock was held for 85.6 ms at p95 and 931.2 ms at most. Preparing a page took 4.4 ms at p95 and its transaction took 78.9 ms. The 131 transactions reaching the automatic checkpoint threshold with all frames copied took 786.1 ms at p95. The other 3,091 took 30.8 ms. The worker recorded 546 complete and 26 partial checkpoints with no busy or failed attempts.

A reader may keep already copied frames in the log while the writer adds a few more. The next measurement counts passive checkpoints attempted with fewer than 384 frames left to copy once the log has reached 768 frames. This keeps the automatic checkpoint at 1,000 frames and full commit durability. Compare the time spent in the transaction, the writer wait and observed screen times separately.

## Background checkpoints

The [26 December profile of b7159dc](https://github.com/alvinhhh/spoke/actions/runs/51948083775/job/160613501818) ran a release build on 50,000 messages. Windows Server 2025 reported four logical Xeon 6973P-C processors, 16 GB of RAM and Hyper-V Video at 64 Hz. The window was 960 × 670 at 100% with animations off. The build ID began with `7f477536` and the fixture ID with `41ebb82c`. Each workload ran once. The earlier profile used a different CPU, so a timing difference alone cannot establish what the worker saved.

| Operation | Idle p95 (ms) | Sync p95 (ms) |
|---|---:|---:|
| Slowest group of cached thread opens | 103.8 | 119.2 |
| Archive, 50 loaded rows | 124.9 | 123.8 |
| Archive, 200 loaded rows | 129.8 | 122.9 |
| Undo, 50 loaded rows | 93.0 | 120.1 |
| Undo, 200 loaded rows | 99.6 | 119.5 |
| Slowest submitted search | 137.7 | 139.6 |
| Typed search | 156.3 | 177.9 |
| Durable Archive, 200 loaded rows | 13.3 | 21.3 |
| Durable Undo, 200 loaded rows | 9.8 | 29.7 |

The first inbox appeared in 815.8 ms idle and 1,269.6 ms during sync. Peak working sets were 287 and 322 MB. The 3,265 sync pages held the engine lock for 47.8 ms at p95 and 795.1 ms at most. A transaction took 43.9 ms at p95. The worker reported 569 complete and 12 partial checkpoints, with no busy or failed attempts. The 116 commits that reached the automatic checkpoint threshold with all frames copied still took 276.4 ms at the median.

Search met the 250 ms target. Some opens and actions exceeded the 100 ms limit for the first matching screen copy. With 200 rows during sync, 111 of 120 Archive attempts needed a second look at the screen. The p95 span from the UI check to observed pixels was 108.4 ms. The last miss and first hit bracketed the p95 between 20.1 and 122.9 ms. This leaves the exact presentation time unresolved.

## Where the writer paused

A [Windows profile of 9769357](https://github.com/alvinhhh/spoke/actions/runs/51942164707/job/160594930252) separated preparing a page from committing it. This was one launch per workload on a Windows Server 2025 VM with four logical EPYC 7763 processors, 16 GB RAM and Hyper-V Video, at 960 × 670, 100% and 64 Hz. The 50,000-message mailbox used fixture `6569a08f` and build `49cc2207`. Animations were off.

| During backfill, in ms | Pages | Median | p95 | Maximum |
|---|---:|---:|---:|---:|
| Prepare the page | 2,836 | 3.3 | 7.4 | 41.3 |
| Commit the transaction | 2,836 | 12.6 | 229.5 | 825.5 |
| Commit when the log reached the threshold and all frames were copied | 270 | 234.7 | 662.1 | 825.5 |
| Commit on other pages | 2,566 | 12.3 | 24.8 | 94.7 |

With 200 rows loaded, Archive took 107.5 ms idle and 109.0 ms during sync to reach the first matching screen copy at p95. Its durable write took 19.3 ms and 228.4 ms respectively. Cached thread opens reached 125.7 ms idle and 120.6 ms during sync in the slowest group. Search reached 170.3 and 188.9 ms, including the typed update. First inbox times were 1,183.4 and 1,235.3 ms. Peak memory was 229 and 264 MB. The VM missed the 100 ms gate for some actions and opens.

This profile predates the background checkpoint worker. The Windows writer now signals a separate connection after page commits. It requests a [passive checkpoint](https://www.sqlite.org/wal.html#checkpointing) once 384 frames remain to copy. Readers can keep an older snapshot, so the log can grow past the automatic checkpoint threshold. A later page can retry. Both connections use full synchronization. The automatic checkpoint stays enabled. After the run on 89a93d31, writers with an active maintenance connection began using a 2,048-frame [automatic checkpoint threshold](https://sqlite.org/pragma.html#pragma_wal_autocheckpoint) so more pages can arrive during a background copy. The worker still retries short tails at 768 frames. Other writers keep the default. The threshold triggers an attempt and does not cap file size.

Timing builds report worker outcomes collected between successive samples for the same mailbox. An attempt that finishes after the last sample is outside the report. A worker may finish during a later page, so its elapsed time cannot be subtracted from that page’s commit time.

## Input to screen with background writes

The [26 December run](https://github.com/alvinhhh/spoke/actions/runs/51936382588/job/160576772120) used source `9de8194`, build `4ec6e583` and fixture `21ed34a3`. The Windows Server 2025 VM reported an AMD EPYC 7763, four logical processors, 16 GB RAM and Hyper-V Video. Each workload had one launch in a 960 × 670 window at 100% scaling and 64 Hz, with animations off. Both used local copies of the encrypted fixture. This is a development profile. Qualification still requires a Windows PC.

| Input to first matching screen copy, p95 in ms | Attempts per launch | Idle | With sync |
|---|---:|---:|---:|
| Single message | 24 | 91.5 | 106.7 |
| Typical thread | 24 | 96.5 | 106.4 |
| Medium thread | 24 | 95.8 | 85.2 |
| Long thread | 24 | 95.4 | 97.6 |
| Longest thread | 24 | 116.9 | 95.3 |
| Archive, 50 rows | 120 | 93.5 | 103.9 |
| Archive, 200 rows | 120 | 104.7 | 108.8 |
| Undo, 50 rows | 120 | 91.1 | 94.8 |
| Undo, 200 rows | 120 | 96.4 | 96.5 |
| Slowest submitted search | 20 per query | 143.1 | 145.8 |
| Typed search | 120 | 179.6 | 188.6 |

The first inbox took 1,115.3 ms idle and 1,023.4 ms during sync. Peak working sets reached 229 and 258 MB. Search met 250 ms. Some opens and archive actions missed 100 ms. A screen copy of the paged archive result took 45.3 ms during sync at p95. The visible time includes that cost.

| Input to durable change, p95 in ms | Idle | With sync |
|---|---:|---:|
| Archive, 50 rows | 15.7 | 232.3 |
| Archive, 200 rows | 19.2 | 257.7 |
| Undo, 50 rows | 11.3 | 24.7 |
| Undo, 200 rows | 10.8 | 206.5 |

The 2,849 backfill commits took 12.6 ms at the median, 281.0 ms at p95 and 1,026.7 ms at most. During sync with 200 rows loaded, the p95 wait for the writer lock on Archive reached 237.5 ms. A row disappearing promptly does not establish that the write met its target.

### Previous run

The [25 December run with immediate Undo](https://github.com/alvinhhh/spoke/actions/runs/51825632452/job/160222462933) used `000555f`, build `0ba2b846` and fixture `a3402bfe`. Windows Server 2025 reported an AMD EPYC 7763, four logical processors, 16 GB RAM and Hyper-V Video. The 960 × 670 window ran at 100% scaling and 64 Hz with animations off. One launch per workload on a virtual machine cannot qualify a release.

These are p95 milliseconds from scheduled input through the first matching screen copy. The larger list has 200 rows. The smaller one has 50. Each launch started with 50,000 messages after a local copy of the fixture. No network was used.

| Operation | Attempts per launch | Idle | With sync |
|---|---:|---:|---:|
| One message | 24 | 93.9 | 98.6 |
| Four messages | 24 | 83.5 | 96.8 |
| Twelve messages | 24 | 86.9 | 101.6 |
| Forty messages | 24 | 94.9 | 112.8 |
| 120 messages | 24 | 102.8 | 103.1 |
| Archive | 120 | 93.9 | 108.9 |
| Archive, larger list | 120 | 94.5 | 107.9 |
| Undo | 120 | 109.7 | 119.8 |
| Undo, larger list | 120 | 106.7 | 120.7 |
| Submitted search, slowest of six queries | 20 per query | 157.4 | 177.7 |
| Typed search | 120 | 256.4 | 259.1 |

The first inbox appeared in 1,963.6 ms idle and 1,206.9 ms with sync. Peak working sets were 233 and 272 MiB. The 2,665 background commits took 12.3 ms at the median and 196.4 ms at p95. During sync, the 40-message group spent 2.1 ms in the engine, 0.9 ms in the bridge, 0.7 ms decoding, 23.1 ms applying the result and 75.7 ms in the screen phase. Each column has its own p95. Across the 1,920 attempts, capturing the matching frame took 31.3 ms at the median and 44.4 ms at p95.

All 480 measured Undo attempts restored the row from memory, then checked the new page against the stored result. During sync in the smaller list the row returned to the model in 21.2 ms at p95. The first matching image took 119.8 ms. The write took 280.4 ms, including a lock wait of 266.9 ms at p95. The final confirmation, which also waits for the screen to settle, took 570.0 ms. The corresponding times for the larger list were 23.8, 120.7, 27.5 and 383.2 ms. Archive writes took 234.8 and 176.0 ms. Both the display and persistence limits matter. The machine and fixture differ from the prior run.

## Before restoring a row from memory

The [25 December Windows Server 2025 run](https://github.com/alvinhhh/spoke/actions/runs/51817887406/job/160197745722) used `0224f3b`, build `780bf2dd` and fixture `2548eff2`. The virtual machine reported an AMD EPYC 9V45, four logical processors, 16 GB RAM and Hyper-V Video. The 960 × 670 window used 100% scaling at 64 Hz with animations off. This run records how long the screen copy itself takes and ties the displayed message to the exact read that supplied it.

These are p95 milliseconds from input to the end of the first matching screen copy. The attempts column is per launch. The larger list starts with 200 rows loaded instead of 50.

| Operation | Attempts | Idle | With sync |
|---|---:|---:|---:|
| One message | 24 | 111.2 | 122.6 |
| Four messages | 24 | 106.8 | 138.4 |
| Twelve messages | 24 | 112.3 | 121.4 |
| Forty messages | 24 | 121.7 | 123.6 |
| 120 messages | 24 | 119.4 | 132.7 |
| Archive | 120 | 111.5 | 121.0 |
| Archive, larger list | 120 | 117.9 | 130.4 |
| Undo | 120 | 123.9 | 180.8 |
| Undo, larger list | 120 | 146.2 | 207.8 |
| Submitted search, slowest of six queries | 20 per query | 155.6 | 154.0 |
| Typed search | 120 | 215.2 | 223.8 |

The first inbox appeared in 1,590.3 ms idle and 692.0 ms with sync, with peak working sets of 239 and 267 MiB. Both launches followed a copy of the fixture. Neither measured startup after a reboot. No network was involved.

Search met 250 ms in both launches. Every thread, archive and undo group exceeded 100 ms. Across 1,920 attempts, copying the matching image took 32.3 ms at the median and 60.4 ms at p95. For a four-message thread during sync the engine took 0.4 ms, the bridge and decoding each took 0.1 ms, applying the result took 26.3 ms and the screen phase took 121.3 ms at p95. Each percentile is independent. Subtracting the copy time would not establish when a user saw the result.

Undo on the larger list spent 97.2 ms waiting for the store lock during sync at p95. The 2,909 page commits took 8.8 ms at the median and 153.7 ms at p95. This run predates the cached row restoration described below. The wait for the write matters even when the row returns immediately. Repeat on a physical PC with normal animations before drawing conclusions about desktop latency.

## First compact run

[Windows Server 2025, 25 December](https://github.com/alvinhhh/spoke/actions/runs/51791565642/job/160113896699) ran the native client from `0bb7540`, fixture `596e0df4`. The machine reported an Intel Xeon Platinum 8573C with four logical processors, 16 GiB RAM, Hyper-V Video and a 64 Hz virtual display. The window measured 960 × 670 at 100% scale. The profile requests 960 × 640 for its content. Animations were off. This was one launch per scenario. It cannot qualify a release.

Each time below is a p95 in milliseconds from input to visible result. Each thread size has 24 samples per scenario. Archive, Undo and typed search have 120 each. Each of six submitted searches has 20. The two archive and Undo sizes begin with 50 and 200 loaded rows.

| Operation | Idle | With sync |
|---|---:|---:|
| One message | 105.1 | 315.5 |
| Four messages | 113.4 | 140.8 |
| Twelve messages | 132.8 | 157.9 |
| Forty messages | 179.9 | 392.8 |
| 120 messages | 427.2 | 550.6 |
| Archive | 108.2 | 129.6 |
| Archive, larger list | 118.7 | 127.2 |
| Undo | 120.8 | 334.4 |
| Undo, larger list | 130.2 | 368.1 |
| Submitted search, slowest query | 168.1 | 702.8 |
| Typed search | 397.5 | 589.2 |

The first visible inbox took 1,794.4 ms in the idle launch and 737.9 ms in the second launch. Peak working sets were 483 and 514 MiB. Neither was a cold start after reboot. The second launch committed 2,943 synthetic pages.

At rest, the 120-message conversation spent 281.3 ms at p95 applying data in WinUI, compared with 2.1 ms in the engine and 1.9 ms in the bridge. Typed input spent 200.8 ms before its first request. During sync, the slowest submitted search spent 506.3 ms before its first request. Archive during sync showed the change in 129.6 ms and took 253.9 ms to persist it. Each column has its own distribution. Adding those percentiles would overstate the total.

## Compact run with folded threads

[Windows Server 2025, 25 December](https://github.com/alvinhhh/spoke/actions/runs/51799573182/job/160139390016) ran `da3df22`, build `fef05e5e` and fixture `f08f3e70`. The VM reported AMD EPYC 9V45, four logical processors, 16 GB RAM and Hyper-V Video. The window measured 960 × 670 at 100% and 64 Hz, with animations off. Each column below is the p95 from input to a screen copy in milliseconds, using the sample counts above. The earlier runner used a different processor and fixture digest. These two runs cannot isolate the effect of a single change.

| Operation | Idle | With sync |
|---|---:|---:|
| One message | 103.3 | 177.5 |
| Four messages | 107.8 | 342.8 |
| Twelve messages | 97.7 | 218.8 |
| Forty messages | 121.5 | 135.8 |
| 120 messages | 114.3 | 369.7 |
| Archive | 108.4 | 124.2 |
| Archive, larger list | 106.8 | 124.5 |
| Undo | 111.9 | 178.6 |
| Undo, larger list | 118.6 | 259.9 |
| Submitted search, slowest query | 151.2 | 487.8 |
| Typed search | 214.2 | 229.1 |

The first visible inbox took 708.2 ms idle and 612.5 ms in the second launch. Peak working sets were 237 and 261 MiB. The second launch applied 2,929 sync pages. Both launches followed a mailbox copy.

Typed search cleared 250 ms in both launches. Five of six submitted searches cleared it during sync. The topic search spent 329.3 ms in the engine at p95 during sync. For a 120-message conversation the engine took 1.7 ms idle and 255.3 ms during sync. The corresponding view updates took 24.3 and 20.3 ms. Waiting for the first matching screen copy took 91.8 and 108.4 ms. The timing includes the cost of capturing a virtual display.

## Where sync delayed the reader

A [second compact run on Windows Server 2025](https://github.com/alvinhhh/spoke/actions/runs/51807289118/job/160163971983) used `de036d8`, build `0ca57cfa` and fixture `4d110491`. The VM reported AMD EPYC 9V45, four logical processors, 16 GB and Hyper-V Video. The app ran at 960 × 670, 100%, 64 Hz with animations off. Startup after the mailbox copy took 890.3 ms idle and 1,158.6 ms during sync. The peak working set was 245 and 261 MiB respectively.

| Operation, p95 in ms | Visible idle | Visible with sync | Lock wait with sync | Active engine time with sync |
|---|---:|---:|---:|---:|
| Four messages | 111.8 | 298.3 | 196.2 | 0.4 |
| 120 messages | 116.9 | 254.0 | 183.1 | 3.4 |
| Archive | 121.7 | 125.5 | 316.6 | 16.7 |
| Undo | 126.0 | 276.8 | 144.4 | 17.5 |
| Rare term | 114.5 | 515.0 | 410.8 | 2.9 |
| Attachment filter | 152.0 | 365.0 | 216.5 | 12.1 |
| Typed search | 224.9 | 280.6 | 0.0 | 7.4 |

The app committed 2,860 background pages. At p95 a page held the store lock for 235.6 ms and the commit itself took 235.0 ms. That wait affected unrelated reads. The archived row disappeared before the write finished. Persistence took 327.5 ms at p95 during sync. Each column is a separate percentile. Even idle, opening a four-message conversation took 26.7 ms from response to frame and 92.8 ms from frame to the first matching screen copy. The screen copy cost needs separate measurement.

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
| `hidden` | the start of the last copy without the result. Only the attempts counted under `misses` contribute |
| `visible` | the end of the first copy of the screen that shows it |
| `stored` | the engine has confirmed the change |

The targets apply to `visible`. For archive and undo, `stored` must meet the same limit.

The report pools raw measured attempts by action and mode across launches, then sorts each timing column independently. Its p95 is the value at rank ⌈95 × n / 100⌉, without interpolation or averaging launch percentiles. Warm-ups and startup are excluded from action percentiles and diagnostic attempt counts, including archive reappearances. Slow attempts remain in the sample. The `writing` rows are a separate subset of attempts that overlapped a timed sync commit; they do not replace the `all` rows. Visible and durable times come from the same attempts, but their p95s can come from different attempts.

The instrument checks that Spoke is in front before injecting keys and when checking the capture region. A detected foreground change, covered region, failed action or incomplete receipt rejects the whole launch; the report does not keep just its successful attempts. Valid elapsed times include scheduling delays and other programs' work. The report flags excess competing CPU use rather than subtracting it.

**Screen observer (schema 5).** `drawnNs` marks the Rendered callback before the UI check. `readyNs` follows the successful check and precedes the signal to the observer. The report gives input to `ready`, the callback work (`uiCheck`), the delay until copying begins (`handoff`) and the full time from ready to visible (`observer`). `firstCopyStartNs` and `firstCopyEndNs` bracket the first post-check capture, whether it matched or missed.

`firstMatchIndex` starts at 1. `hitRate` is the percentage of measured attempts matching on copy 1 for each action and load. On misses, `retry` spans the first copy’s end through the matching copy’s end, including cumulative `dwmFlushNs` waits before the match. Later waits for stability are excluded. The final copy must start at least 150 ms after the first stable copy ends. Older receipts omit these diagnostics. All capture costs through the match remain in `visible`.

Up to and including the profile of `b7159dc`, the observer waited for `DwmFlush` before every retry. It now samples the same region of the desktop about every 8 ms for up to 16 retries or 128 ms, then resumes waiting for the compositor before each copy. Slow captures and timer delays count in full. There is no attempt to catch up. An early miss can now have zero flush time. The pixel match, stability interval and target checks stay the same.

**Restoring a row.** In a single-pane inbox, pressing Z after one completed archive can put the row back from memory. This requires the same mailbox, query and neighbors, in order. The preview keeps any edits to the surviving rows. A pending write, changed list, open message or multiple selection uses the ordinary refresh. The write still goes through the queue. A failed write retracts the preview and reports the failure.

Schema 4 records the instant the row was restored and a separate confirmation time. The benchmark checks selection and order through each redraw and refresh, then compares the final inbox with the actual page from a read issued after the write. It records `confirmed` only after the screen and the mailbox settle. That includes the deliberate wait for a stable image. The report counts how often each Undo path ran. Only a verified restoration may precede its database result. Older receipts keep the original check that the list arrived before the redraw.

For each cached open, the report records the first inbox update after the keystroke. `mergeBeforeDraw` and `mergeBeforeCopy` count updates that started by the first matching frame and screen capture, respectively. `waiting` counts updates that ran while the prepared messages waited for the UI thread. `maxOverlapMs` is the longest intersection of those two intervals. An overlap alone cannot tell us how much sooner the reader would have appeared without the update.

A sync may refresh the reader again while the screen settles. For a thread, the instrument records the latest message object at the first qualifying frame, then finds the engine call that supplied that object. An identical copy returned later cannot stand in for it. The report rejects a missing match or data decoded after the frame. An [earlier run](https://github.com/alvinhhh/spoke/actions/runs/51813787005/job/160184622487) failed this timing check because the instrument used the last read during the trial. No measurements from that run count.

The report also shows `lockWait` and `active` for the complete engine calls that served each action. These diagnostics can extend past the first visible update. `lockWait` measures time waiting for the relevant store lock. List and thread calls now acquire separate read locks. `active` is elapsed engine time minus that wait, including database I/O and time off CPU. Undo adds the durations of its write and its list refresh. Archive includes its write even when it finishes after the row disappears. Keep these two columns separate from the visible phases below.

The sync table covers every backfill page, including warm-up. It gives sample count, p50, p95 and maximum in milliseconds for lock acquisition, lock hold time and the page commit. A page can take the lock more than once. Hold includes the commit and the checks either side of it. Commit timing requires a shared clock. A missing interval contributes no sample to that row.

When available, the sync table also splits work inside the write transaction into preparation and the final SQLite commit. Preparation includes indexing and thread updates. The commit includes any automatic checkpoint. Immediately after the write, a read-only [NOOP query](https://www.sqlite.org/c3ref/wal_checkpoint_v2.html) reports the number of log frames and how many have reached the database. The report groups commits by whether the log reached the automatic threshold with every frame copied. That shows a correlation. It cannot identify which operation copied the frames. Older receipts omit the split.

**Looking at the screen.** The app copies the place of the result before the input, and again for every picture that Windows composes after the frame, until nothing has moved for 150 ms. The last copy is the final picture. Only what stands out from the background and was not there before counts as the result. A copy shows it when it is at least halfway from the old picture to the final one, and so are all later copies. A place that stays blank, unchanged or in motion ends the launch without a result.

For search, the capture starts in the subject column identified before the input. The first four rows, or all rows if fewer, must have the expected subjects and matching passages. Only pixels on those text lines can prove that results appeared. Otherwise a keyboard focus outline moving down by one line could resemble a previous result. The full strip must remain within two gray levels of the final copy for 150 ms. A timeout reports the number of changed pixels, old-image similarity and displacement without recording the query or the message text.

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

When archive or Undo redraws from memory, the visible phases are `received`, `apply` and `screen`. The report still measures storage and both Undo calls in full.

Spoke starts a local lookup after 35 ms without another edit. While an input method is composing characters, it waits 140 ms and searches only the local cache. It uses the text property directly. The delayed TextChanged event from WinUI still handles saved-search suggestions. The typed search clock starts at the last keypress, so it includes the 40 ms wait and any delay before WinUI delivers the edit.

When there are at least three older messages, the reader initially shows the latest message and a control for the earlier ones. The test checks the full ordered message list, the count behind the closed control, the latest body text and its position in the viewport. The smoke run also opens both pages of a 40-message conversation using UI Automation, reads the oldest body and closes the history. Those interactions are outside the timing sample.

**Sync lock timing.** A page can hold the engine lock three times. The worker looks up the mailbox, writes the page, then records the sync result. The write includes two message counts, one on either side of the page commit. Adding those counts to the write would double-count that time.

New receipts include all three intervals in `lockTiming`. For each Archive and Undo variant, the report selects the measured attempt with the longest lock wait and shows which parts of sync overlapped its native calls. The CSV includes overlaps for each attempt in nanoseconds. Each call runs from `encodedNs` to `returnedNs`. This window includes work after the wait, so overlap alone does not establish which operation caused a delay. Missing intervals in older receipts or an unavailable shared clock leave these fields empty. None of these timings affects the screen target.

## Workload

One launch measures `start`, warms up for 10 rounds and then measures 120. The order is that of the Apple app: one conversation, one search, back to the inbox, one typed search, then an archive and its undo in the long list and in the one of `personal`. Each length of a conversation has 24 attempts per launch, each search 20 and everything else 120.

Before an input the app is at rest, and a random pause with a mean of 30 ms passes.

**Sync.** While an attempt runs, the engine adds 12 older messages to one account, then to the other, with 50 to 150 ms between them. After each page the window waits for any foreground list request, then refreshes its list as it does after a real sync. There is no network to wait for, so this is denser than a real sync. The sync begins after `start`.

**Checks.** The rows must be those of the fixture, in order and with their text in place. An open conversation must have the expected messages and the text of the newest one. An archive must change one conversation, and the undo must restore the list. Any difference ends the launch.

## Run

The PC needs an x64 processor, PowerShell 7, the .NET 11 SDK, Rust and a screen with room for a window of 1140 by 640 at its scaling. The 800-message smoke test can also use a 960-wide window on smaller screens. Connect the power supply, choose an English keyboard layout, turn on Do not disturb and close other programs. Then leave the computer alone. A window in front, a pointer over the app or a missed key ends the launch.

```powershell
pwsh native/windows/benchmark.ps1 run -Smoke -Launches 1   # do the steps work?
pwsh native/windows/benchmark.ps1                          # 5 idle and 5 sync launches
pwsh native/windows/benchmark.ps1 report target/windows-benchmark/receipts/<time> -RequireTargets
```

The Windows benchmark uses the same x64 target and static runtime as the regular build. On the native checks runner, the two builds share [Cargo's intermediate files](https://doc.rust-lang.org/cargo/reference/build-cache.html). The benchmark DLL goes into a separate directory. The job checks that the packaged engine's hash stays the same.

The fixed waits of ten launches alone take about 40 minutes. Each smoke test process has five minutes to exit. Full runs allow an hour per process. If the app hangs during shutdown, the script fails the run and preserves any receipt, fault report and screen captures in the local output folder.

### Smaller screens

The [Windows timing workflow](../.github/workflows/windows-timing.yml) runs the full 50,000-message workload at a requested 960 by 640. The reported window can include extra space for its title bar. It runs on a standard Windows virtual desktop in a public repository. Each scenario has one launch with ten warm-up rounds and 120 measured rounds. Read the timing tables in the job log. The workflow keeps no pictures or mailboxes.

```powershell
pwsh native/windows/benchmark.ps1 run -CompactProfile -Launches 1
pwsh native/windows/benchmark.ps1 report target/windows-benchmark/receipts/<time> -CompactProfile
```

If Escape times out on the way back to the inbox, the failure line reports the previous action, round, search state and keyboard focus. It also checks the row count, order and first four visible rows. A wrong query or order points to stale results. A correct page with a missing container or text points to layout or row reuse. The check runs after the timeout and records no message text.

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

Times ending in `Ns` are nanoseconds on the performance counter, except the durations `engineNs`, `commandWaitNs`, `waitNs` and `holdNs`. Schema 2 adds `commandWaitNs` to each call. Schema 1 results remain readable with the two extra columns blank. A report requires the same schema across all inputs. `hiddenNs` is the start of the last copy without the result, or the frame if there is none. Schema 3 adds `hiddenEndNs` and `visibleStartNs`. A zero `hiddenEndNs` means the first copy already contained the result. In this case the report leaves `hidden` blank. The screen table separates the duration of the last copy without the result (`missCapture`), the interval to the next copy (`gap`), and the duration of the first matching copy (`capture`). The first two require a miss. These costs remain in `visible`. Earlier schemas have no copy durations.

The reader table also splits each thread size by synthetic mailbox. A work thread and a personal thread can contain different amounts of text at the same message count. Compare the engine, rendering and capture times separately. The combined sample still determines whether the target was met. A target that doesn’t match the fixture for that size appears as `unknown`.

Schema 7 breaks down each thread open. `queue` ends when the binding worker starts. `decode` covers the response through deserialization. `afterDecode` covers bookkeeping before the worker inspects the messages. `prepareBody` includes checking which panels can be reused and splitting text into styled runs where needed. `returnToUi` includes task completion, scheduling and the check that the thread is still active. `render` runs from applying that result to the first frame callback, including layout and the wait for a frame. It measures elapsed time, not just CPU time. `screen` covers the remaining wait for visible pixels. Compare `visible` directly with the target. Percentiles of the separate intervals do not add up to the percentile of the whole.

**Memory** is the working set after the start, after the warm-up and at the end, its peak, the private memory and the managed heap. It includes the measurement. `MB to measure` is what its pictures hold.

`returned` marks an archive whose row was in the list again for a moment. From its code, a page of the sync could cause that if it reloads the list before the change is stored.

### Archive and Undo diagnostics

For each action the receipt can include a `layout` record. It gives the list height at input and first draw, whether a notice was already open, and the times the first notice appeared and a refreshed page began and finished merging. A zero timestamp means that event did not occur before the window settled. The report counts resizes and how often these events preceded drawing or copying the result. Compare these counts when diagnosing a slow action. They do not change the timing window, sample set or release criteria.

## Limits

- A copy shows what Windows composed. The display adds its own delay.
- Copying takes time, and `visible` counts until its end. It is an upper bound.
- Keys start in the app's process, not at a keyboard. `search.*` starts with a message to the window and not with a key.
- The measurement shares the processor with the app. One core is busy for up to 17 ms before an input, and the app compares its rows with the fixture after each frame until they fit.
- The mailbox grows by 12 messages with each page of the sync.
- `start` follows a fresh copy of the mailbox, so its files are cached. Only `cold` avoids that.
- Each run keeps the same window size and leaves the reading pane closed. From receipt version 6, the preview appears below the subject. The 960-wide window shows mailboxes and a 772-wide list. At 1100, it shows both sidebars and a 667-wide list. Widths are in logical pixels at standard text size.
- Older receipts used a single-line list. Compare results only within the same layout. The [first profile after adding sidebars](https://github.com/alvinhhh/spoke/actions/runs/52009473399) failed the old layout check, so it has no valid times.
- There is no provider. An archive is stored, not sent.
