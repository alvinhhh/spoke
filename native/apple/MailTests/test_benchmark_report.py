"""Offline tests for the Apple benchmark receipt reader. No mail store is used."""

import contextlib
from copy import deepcopy
import importlib.util
import io
from pathlib import Path
import unittest


root = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location("report", root / "tools/benchmark-report.py")
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)


def receipt(smoke=True, sync=False):
    host = dict(platform="macOS", machine="test", processor="test", memoryBytes=16, cores=6,
                thermalState=0, lowPower=False, load=[1, 1, 1],
                window=dict(active=True, visible=True, width=1200, height=800, scale=2,
                            compactList=False, readerBesideList=False))
    run = dict(schema=2, endpoint="displayLinkTarget", scenario="sync" if sync else "idle",
               build="a"*64, fixture="b"*64, os="Test", startHost=host, endHost=deepcopy(host),
               peakRSSBytes=1024, swiftDebug=False, rustDebug=False, messages=800 if smoke else 50000,
               rounds=3 if smoke else 120, storeOpenNs=1000, appStartNs=10, raw=[], backfill=[])
    for serial, (trial, name) in enumerate(report.schedule(smoke), 1):
        start = 1000 * serial
        calls = []
        kind = name.split(".")[0]
        ops = {"thread": ["thread"], "archive": ["mutate", "list"], "undo": ["undo", "list"]}
        for index, op in enumerate(ops.get(kind, ["list"])):
            begin = start + 50 + 120 * index
            calls.append(dict(beginNs=begin, endNs=begin+100, queuedNs=10, engineNs=70, bindingNs=20,
                              op=op, own=True, lane="write" if op in ("mutate", "undo") else "read",
                              limit=200 if name.endswith(".paged") else 60, offset=0))
        run["raw"].append(dict(name=name, serial=serial, trial=trial, startNs=start,
                               dispatchNs=15, drawNs=300, callbackNs=320, visibleNs=400,
                               refreshNs=100, calls=calls))
        if sync:
            i = len(run["backfill"])
            run["backfill"].append(dict(accountId=("work", "personal")[i % 2], messages=12,
                                        debugAssertions=False, next=25000+12*(1+i//2),
                                        startNs=start, endNs=start+500, commitStartNs=start+100,
                                        commitEndNs=start+200, waitNs=5, holdNs=120))
    return run


class ReportTests(unittest.TestCase):
    def test_full_schedule_and_warmup(self):
        rows = report.validate(receipt(smoke=False))
        self.assertEqual(len(rows), 1 + 8 * (120 + 10))
        measured = [row["name"] for row in rows if row["trial"] >= 0]
        self.assertEqual(measured.count("search.rare"), 20)
        self.assertEqual(measured.count("thread.single"), 24)
        self.assertEqual(measured.count("archive.paged"), 120)
        self.assertEqual(rows[0]["name"], "storeToInbox")
        self.assertEqual(report.p95(range(1, 21)), 19)
        self.assertEqual(report.p95(range(1, 22)), 20)

    def test_simulator_never_uses_a_past_deadline(self):
        run = receipt()
        run["endpoint"] = "simulatorPresentation"
        for host in ("startHost", "endHost"):
            run[host]["platform"] = "iOS Simulator"
        for row in run["raw"]:
            row["predictedNs"] = row["startNs"] + row["visibleNs"]
        sample = run["raw"][1]
        sample.update(predictedNs=sample["startNs"] + 310, visibleNs=320)
        rows = report.validate(run, True)
        self.assertEqual(rows[1]["visibleNs"], 320)
        self.assertEqual(rows[2]["visibleNs"], 400)
        for wrong in (310, 321):
            sample["visibleNs"] = wrong
            with self.assertRaises(ValueError):
                report.validate(run, True)
        sample["visibleNs"] = 320
        for host in ("startHost", "endHost"):
            run[host]["platform"] = "iOS"
        with self.assertRaises(ValueError):
            report.validate(run, True)
        run["endpoint"] = "displayLinkTarget"
        with self.assertRaises(ValueError):
            report.validate(run, True)

    def test_reader_phases_split_only_the_time_after_the_response(self):
        run = receipt()
        sample = run["raw"][1]
        baseline = report.validate(run, True)[1]
        self.assertIsNone(baseline["replyToMainNs"])
        # The loading view can appear before the engine returns.
        sample.update(applyThread=dict(startNs=2170, endNs=2185),
                      pushReader=dict(startNs=2040, endNs=2100))
        row = report.validate(run, True)[1]
        phases = (row["replyToMainNs"], row["applyThreadNs"], row["appliedToDrawNs"])
        self.assertEqual(phases, (20, 15, 115))
        self.assertEqual(sum(phases), baseline["replyToDrawNs"])
        self.assertEqual((row["pushStartNs"], row["pushReaderNs"]), (40, 60))
        self.assertEqual(row["visibleNs"], baseline["visibleNs"])
        for begin, end in ((2149, 2150), (2151, 2150), (2151, 2301)):
            sample["applyThread"] = dict(startNs=begin, endNs=end)
            with self.assertRaises(ValueError):
                report.validate(run, True)
        del sample["applyThread"]
        run["raw"][0]["pushReader"] = dict(startNs=1050, endNs=1100)
        with self.assertRaises(ValueError):
            report.validate(run, True)

    def test_reader_visibility_checks_do_not_move_the_display_target(self):
        run = receipt()
        sample = run["raw"][1]
        trace = dict(creationNs=2299, registeredNs=2301, firstCheckNs=2303, hiddenCallbacks=1,
                     rejected=[dict(callbackNs=2317, predictedNs=2316)])
        sample["display"] = trace
        row = report.validate(run, True)[1]
        self.assertEqual((row["firstCheckWaitNs"], row["visibilityWaitNs"]), (2, 14))
        self.assertEqual((row["hiddenCallbacks"], row["rejectedCallbacks"]), (1, 1))
        self.assertEqual(row["visibleNs"], 400)
        for change in (dict(firstCheckNs=2300), dict(firstCheckNs=2318), dict(hiddenCallbacks=-1)):
            sample["display"] = trace | change
            with self.assertRaises(ValueError):
                report.validate(run, True)
        del trace["firstCheckNs"]
        sample["display"] = trace
        with self.assertRaises(ValueError):
            report.validate(run, True)

    def test_display_link_diagnostics_keep_the_original_target(self):
        run = receipt()
        baseline = report.validate(run, True)[0]
        self.assertIsNone(baseline["rejectedCallbacks"])
        trace = dict(creationNs=1290, registeredNs=1301, beforeWaitNs=1303,
                     rejected=[dict(callbackNs=1310, predictedNs=1309), dict(callbackNs=1315)])
        run["raw"][0]["display"] = trace
        row = report.validate(run, True)[0]
        self.assertEqual(row["visibleNs"], baseline["visibleNs"])
        self.assertEqual(row["drawToCallbackNs"] + row["callbackToTargetNs"], row["drawToTargetNs"])
        self.assertEqual((row["linkCreationNs"], row["linkRegistrationNs"], row["firstCallbackWaitNs"],
                          row["drawToWaitNs"], row["rejectedCallbacks"]), (10, 1, 9, 3, 2))
        del trace["beforeWaitNs"]
        trace["rejected"] = []
        row = report.validate(run, True)[0]
        self.assertIsNone(row["drawToWaitNs"])
        self.assertEqual((row["firstCallbackWaitNs"], row["rejectedCallbacks"]), (19, 0))
        for change in (dict(creationNs=1302), dict(registeredNs=1299), dict(beforeWaitNs=1321),
                       dict(rejected=[dict(callbackNs=1310, predictedNs=1311)]),
                       dict(rejected=[dict(callbackNs=1310), dict(callbackNs=1309)])):
            with self.subTest(change=change), self.assertRaises(ValueError):
                run["raw"][0]["display"] = trace | change
                report.validate(run, True)

    def test_run_loop_stops_at_first_callback_even_if_rejected(self):
        run = receipt()
        sample = run["raw"][0]
        baseline = report.validate(run, True)[0]
        self.assertIsNone(baseline["runLoopWaitNs"])
        sample["display"] = dict(creationNs=1290, registeredNs=1301, beforeWaitNs=1303,
                                 rejected=[dict(callbackNs=1310, predictedNs=1309)],
                                 runLoop=dict(waitNs=7, wakeCount=2, cpuNs=1))
        row = report.validate(run, True)[0]
        self.assertEqual(row["visibleNs"], baseline["visibleNs"])
        self.assertEqual((row["runLoopWaitNs"], row["runLoopWakeCount"], row["mainThreadCpuNs"]), (7, 2, 1))
        for loop in (None, {}, dict(waitNs=0), dict(waitNs=8, wakeCount=1), dict(waitNs=1, wakeCount=0),
                     dict(waitNs=0, wakeCount=-1), dict(waitNs=0, wakeCount=0, cpuNs=True)):
            with self.subTest(loop=loop), self.assertRaises(ValueError):
                sample["display"]["runLoop"] = loop
                report.validate(run, True)
        sample["display"].update(beforeWaitNs=1311, runLoop=dict(waitNs=0, wakeCount=0))
        with self.assertRaises(ValueError):
            report.validate(run, True)
        # Older traces observed the first wait through the accepted callback.
        del sample["display"]["runLoop"]
        self.assertEqual(report.validate(run, True)[0]["drawToWaitNs"], 11)
        del sample["display"]["beforeWaitNs"]
        sample["display"]["runLoop"] = dict(waitNs=1, wakeCount=1)
        with self.assertRaises(ValueError):
            report.validate(run, True)
        sample["display"]["runLoop"] = dict(waitNs=0, wakeCount=0)
        row = report.validate(run, True)[0]
        self.assertEqual(row["runLoopWaitNs"], 0)
        self.assertIsNone(row["mainThreadCpuNs"])

    def test_half_open_intervals(self):
        run = receipt(sync=True)
        pages = run["backfill"]
        for i, (left, right) in enumerate([(-10, 0), (-10, 10), (300, 350), (400, 480)], 15):
            start = run["raw"][i]["startNs"]
            pages[i].update(startNs=start-50, commitStartNs=start+left, commitEndNs=start+right)
        a, b, c, d = report.validate(run, True)[15:19]
        self.assertEqual([r["commitOverlapNs"] for r in (a, b, c, d)], [0, 10, 50, 0])
        self.assertTrue(b["busyAtInput"] and b["busyBeforeDraw"])
        self.assertFalse(c["busyAtInput"] or c["busyBeforeDraw"])

    def test_phase_accounting(self):
        run = receipt()
        sample = next(s for s in run["raw"] if s["name"] == "archive")
        sample["calls"].append(dict(sample["calls"][-1], op="thread"))
        phases = report.phases(sample)
        self.assertEqual([phases[k] for k in report.PHASES], [400, 15, 35, 20, 140, 40, 20, 30, 100, 100])
        sample["calls"][1]["own"] = False
        with self.assertRaises(ValueError):
            report.phases(sample)

    def test_reject_missing_wrong_and_stale(self):
        for mutate in (
            lambda r: r.update(failure="timeout"),
            lambda r: r.update(rustDebug=True),
            lambda r: r["endHost"]["window"].update(visible=False),
            lambda r: r["raw"].pop(),
            lambda r: r["raw"][1].update(startNs=1000),
            lambda r: r["raw"][1].update(visibleNs=320),
            lambda r: r["raw"][1]["calls"][0].update(own=False),
            lambda r: r["raw"][1]["calls"][0].update(endNs=2301, engineNs=221),
            lambda r: r["raw"][2]["calls"][0].update(limit=200),
            lambda r: r["raw"][2]["calls"][0].update(bindingNs=-1),
            lambda r: r["backfill"][1].update(messages=0),
            lambda r: r["backfill"][1].update(commitStartNs=5000),
            lambda r: r["backfill"].__delitem__(slice(2, None)),
        ):
            run = receipt(sync=True)
            mutate(run)
            with self.assertRaises(ValueError):
                report.validate(run, True)
        with self.assertRaises(ValueError):
            report.validate(receipt())

    def test_no_pooled_mismatched_or_duplicate_runs(self):
        with contextlib.redirect_stdout(io.StringIO()):
            first, second = receipt(), receipt(sync=True)
            with self.assertRaisesRegex(ValueError, "duplicate"):
                report.report([first, second], True, False)
            second["appStartNs"] += 1
            self.assertEqual(len(report.report([first, second], True, False)), 62)
            with self.assertRaisesRegex(ValueError, "five full"):
                report.report([first, second], True, True)
            second["build"] = "f"*64
            with self.assertRaisesRegex(ValueError, "mixed"):
                report.report([first, second], True, False)

    def test_strict_targets_require_both_scenarios_and_use_unrounded_values(self):
        runs = [receipt(smoke=False, sync=i % 2 == 0) for i in range(10)]
        for i, run in enumerate(runs):
            run["appStartNs"] += i
        with contextlib.redirect_stdout(io.StringIO()):
            report.report(runs, False, True)
            with self.assertRaisesRegex(ValueError, "five full"):
                report.report(runs[::2], False, True)
            # Scale the complete timeline so every visible sample is exactly 100 ms.
            for run in runs:
                for record in [run, *run["raw"], *run["backfill"],
                               *(call for sample in run["raw"] for call in sample["calls"])]:
                    for key in record:
                        if key.endswith("Ns"):
                            record[key] *= 250000
            with self.assertRaisesRegex(ValueError, "at/above target") as raised:
                report.report(runs, False, True)
            self.assertIn("thread.single", str(raised.exception))
            self.assertNotIn("search.rare", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
