#!/usr/bin/env python3
"""Validate and summarize matching Spoke Apple benchmark receipts, entirely offline."""

import argparse
from bisect import bisect_right
from collections import Counter, defaultdict
import csv
import json
import math
from pathlib import Path
import re
import sys


THREADS = ("typical", "single", "medium", "long", "longest")
SEARCHES = ("rare", "common", "subject", "filter", "unique", "topic")
PHASES = ("visibleNs", "dispatchNs", "beforeCallNs", "queuedNs", "engineNs",
          "bindingNs", "betweenCallsNs", "replyToDrawNs", "drawToTargetNs", "refreshNs")


def check(condition, reason):
    if not condition:
        raise ValueError(reason)


def number(record, key, minimum=0):
    value = record[key]
    check(type(value) is int and minimum <= value < 2**64, f"invalid {key}")
    return value


def p95(values):
    values = sorted(values)
    return values[(95 * len(values) - 1) // 100]


def schedule(smoke):
    yield -100, "storeToInbox"
    warm, rounds = (2, 3) if smoke else (10, 120)
    for trial in range(-warm, rounds):
        i = trial if trial >= 0 else trial + warm
        yield trial, "thread." + THREADS[(i + 1) % 5]
        yield trial, "search." + SEARCHES[i % (2 if smoke else 6)]
        yield trial, "list.inbox"
        yield trial, "typed.update"
        if not smoke:
            yield trial, "archive.paged"
            yield trial, "undo.paged"
        yield trial, "archive"
        yield trial, "undo"


def host_key(host):
    window = host["window"]
    check(window["active"] is True and window["visible"] is True, "hidden window")
    for key in ("width", "height", "scale"):
        value = window[key]
        check(type(value) in (float, int) and math.isfinite(value) and value > 0, key)
    for key in ("readerBesideList", "compactList"):
        check(type(window[key]) is bool, key)
    check(host["platform"] in ("iOS", "macOS", "iOS Simulator"), "unknown platform")
    for key in ("machine", "processor"):
        check(isinstance(host[key], str) and host[key], key)
    number(host, "thermalState")
    check(type(host["lowPower"]) is bool, "missing power state")
    load = host["load"]
    check(isinstance(load, list) and len(load) in (0, 3) and
          all(type(x) in (int, float) and math.isfinite(x) and x >= 0 for x in load), "load")
    return (host["platform"], host["machine"], host["processor"], number(host, "memoryBytes", 1),
            number(host, "cores", 1), json.dumps(window, sort_keys=True))


def intervals(run):
    pages = run["backfill"]
    check(isinstance(pages, list), "missing backfill")
    if run["scenario"] == "idle":
        check(not pages, "backfill in idle run")
    else:
        check(len(pages) >= run["rounds"], "insufficient backfill")
    commits = []
    previous = run["storeOpenNs"]
    for i, page in enumerate(pages):
        check(page["accountId"] == ("work", "personal")[i % 2] and
              number(page, "messages") == 12 and page["debugAssertions"] is False and
              number(page, "next") == 25000 + 12 * (1 + i // 2), "bad page or cursor")
        start, end = number(page, "startNs"), number(page, "endNs")
        left, right = number(page, "commitStartNs"), number(page, "commitEndNs")
        hold, wait = number(page, "holdNs"), number(page, "waitNs")
        check(previous <= start <= left < right <= end and
              right - left <= hold <= hold + wait <= end - start, "invalid commit interval")
        previous = end
        commits.append((left, right))
    return commits


def phases(sample, simulator=False):
    name, start = sample["name"], sample["startNs"]
    dispatch, draw, callback, visible, refresh = (
        number(sample, key) for key in ("dispatchNs", "drawNs", "callbackNs", "visibleNs", "refreshNs"))
    check(dispatch <= draw <= callback <= visible and 0 < refresh < 10**9, "invalid frame")
    if simulator:
        predicted = number(sample, "predictedNs", 1)
        check(visible + start == max(predicted, start + callback), "invalid simulator observation")
    else:
        check(callback < visible and ("predictedNs" not in sample or
              number(sample, "predictedNs", 1) == start + visible), "invalid frame")
    kind = name.split(".")[0]
    required = {"thread": ["thread"], "archive": ["mutate", "list"],
                "undo": ["undo", "list"]}.get(kind, ["list"])
    cursor = start + dispatch
    previous = start
    chain = []
    check(isinstance(sample["calls"], list), "missing calls")
    for call in sample["calls"]:
        begin, end = number(call, "beginNs", 1), number(call, "endNs", 1)
        check(previous <= end <= start + draw and end > start and
              end - begin == sum(number(call, key) for key in ("queuedNs", "engineNs", "bindingNs")),
              "call outside draw or bad phase accounting")
        previous = end
        check(type(call["own"]) is bool and call["lane"] in ("read", "write", "sync") and
              isinstance(call["op"], str), "invalid attribution")
        if not call["own"]:
            continue
        check(begin >= start + dispatch, "owned call before dispatch")
        if not required or call["op"] != required[0]:
            continue  # e.g. auto-open after a list
        check(begin >= cursor, "overlapping critical calls")
        op = required.pop(0)
        check(call["lane"] == ("write" if op in ("mutate", "undo") else "read"), "wrong lane")
        if op == "list":
            check(number(call, "limit") == (200 if name.endswith(".paged") else 60)
                  and number(call, "offset") == 0, "wrong page shape")
        chain.append(call)
        cursor = end
    check(not required, "missing owned call before draw")
    result = dict(dispatchNs=dispatch, beforeCallNs=chain[0]["beginNs"] - start - dispatch,
                  betweenCallsNs=sum(b["beginNs"] - a["endNs"] for a, b in zip(chain, chain[1:])),
                  replyToDrawNs=start + draw - cursor, drawToTargetNs=visible - draw)
    for key in ("queuedNs", "engineNs", "bindingNs"):
        result[key] = sum(call[key] for call in chain)
    check(sum(result.values()) == visible, "inconsistent sample")
    return dict(result, visibleNs=visible, refreshNs=refresh)


def reader_timing(sample, phases):
    """Split reply-to-draw. Navigation can start before the engine responds."""
    result = dict(replyToMainNs=None, applyThreadNs=None, appliedToDrawNs=None,
                  pushStartNs=None, pushReaderNs=None)
    start = sample["startNs"]
    draw = start + sample["drawNs"]
    for name in ("applyThread", "pushReader"):
        if name not in sample:
            continue
        interval = sample[name]
        check(sample["name"].startswith("thread.") and isinstance(interval, dict)
              and {"startNs", "endNs"} <= interval.keys(), "invalid reader interval")
        begin, end = number(interval, "startNs"), number(interval, "endNs")
        check(start + sample["dispatchNs"] <= begin <= end <= draw, "reader outside input and draw")
        if name == "applyThread":
            reply = draw - phases["replyToDrawNs"]
            check(reply <= begin, "applied before thread reply")
            result.update(replyToMainNs=begin - reply, applyThreadNs=end - begin,
                          appliedToDrawNs=draw - end)
        else:
            result.update(pushStartNs=begin - start, pushReaderNs=end - begin)
    return result


def display_timing(sample):
    """Decompose the existing presentation estimate, including any missed deadlines."""
    start = sample["startNs"]
    draw = start + sample["drawNs"]
    callback = start + sample["callbackNs"]
    result = dict(drawToCallbackNs=callback - draw,
                  callbackToTargetNs=sample["visibleNs"] - sample["callbackNs"],
                  linkCreationNs=None, linkRegistrationNs=None, firstCallbackWaitNs=None,
                  drawToWaitNs=None, rejectedCallbacks=None, runLoopWaitNs=None,
                  runLoopWakeCount=None, mainThreadCpuNs=None,
                  firstCheckWaitNs=None, visibilityWaitNs=None, hiddenCallbacks=None)
    if "display" not in sample:
        return result
    trace = sample["display"]
    creation, registered = number(trace, "creationNs"), number(trace, "registeredNs")
    check(start + sample["dispatchNs"] <= creation <= draw <= registered <= callback, "invalid link setup")
    if "beforeWaitNs" in trace:
        wait = number(trace, "beforeWaitNs")
        check(registered <= wait <= callback, "invalid run loop observation")
        result["drawToWaitNs"] = wait - draw
    rejected = trace["rejected"]
    check(isinstance(rejected, list), "invalid rejected callbacks")
    previous = registered
    for tick in rejected:
        observed = number(tick, "callbackNs")
        check(previous <= observed <= callback and
              ("predictedNs" not in tick or number(tick, "predictedNs") <= observed),
              "invalid rejected callback")
        previous = observed
    first = rejected[0]["callbackNs"] if rejected else callback
    if "firstCheckNs" in trace:
        checked = number(trace, "firstCheckNs")
        check(registered <= checked <= first and "hiddenCallbacks" in trace, "invalid visibility check")
        result.update(firstCheckWaitNs=checked - registered, visibilityWaitNs=first - checked,
                      hiddenCallbacks=number(trace, "hiddenCallbacks"))
    elif "hiddenCallbacks" in trace:
        check(number(trace, "hiddenCallbacks") == 0, "missing first visibility check")
    if "runLoop" in trace:
        check(trace.get("beforeWaitNs", first) <= first, "wait after the first callback")
        loop = trace["runLoop"]
        check(isinstance(loop, dict) and {"wakeCount", "waitNs"} <= loop.keys(), "incomplete run loop record")
        wakes, elapsed = number(loop, "wakeCount"), number(loop, "waitNs")
        if wakes:
            check("beforeWaitNs" in trace and trace["beforeWaitNs"] + elapsed <= first,
                  "wait outside the first callback interval")
        else:
            check(elapsed == 0, "wait without a matching wake")
        result.update(runLoopWakeCount=wakes, runLoopWaitNs=elapsed,
                      mainThreadCpuNs=number(loop, "cpuNs") if "cpuNs" in loop else None)
    result.update(linkCreationNs=draw - creation, linkRegistrationNs=registered - draw,
                  firstCallbackWaitNs=first - registered, rejectedCallbacks=len(rejected))
    return result


def validate(run, smoke=False):
    simulator = run["endpoint"] == "simulatorPresentation" and run["startHost"]["platform"] == "iOS Simulator"
    check(run.get("failure") is None and run["schema"] == 2 and (run["endpoint"] == "displayLinkTarget" or simulator),
          "failed run or incompatible receipt")
    check(run["swiftDebug"] is False and run["rustDebug"] is False, "debug build")
    check(run["scenario"] in ("sync", "idle"), "scenario")
    check((number(run, "messages"), number(run, "rounds")) == ((800, 3) if smoke else (50000, 120)),
          "wrong workload (use --smoke for 800 messages)")
    for key in ("build", "fixture"):
        check(re.fullmatch(r"[0-9a-f]{64}", run[key]), f"invalid {key}")
    check(isinstance(run["os"], str) and run["os"], "OS")
    check(host_key(run["startHost"]) == host_key(run["endHost"]), "host or layout changed")
    number(run, "peakRSSBytes", 1)
    first = number(run, "storeOpenNs", 1)
    check(number(run, "appStartNs", 1) <= first, "invalid app start")
    expected = list(schedule(smoke))
    check(isinstance(run["raw"], list) and len(run["raw"]) == len(expected), "incomplete schedule")
    commits = intervals(run)
    ends = [end for _, end in commits]
    rows = []
    previous = first
    for serial, (sample, (trial, name)) in enumerate(zip(run["raw"], expected), 1):
        check(number(sample, "serial") == serial and number(sample, "trial", -100) == trial
              and sample["name"] == name, f"unexpected sample {serial}")
        start = number(sample, "startNs", 1)
        check(start >= previous and (serial > 1 or start == first), "overlapping samples or wrong start")
        parts = phases(sample, simulator)
        previous = start + parts["visibleNs"]
        draw = start + sample["drawNs"]
        overlapping = []
        for i in range(bisect_right(ends, start), len(commits)):
            left, right = commits[i]
            if left >= previous:
                break
            overlapping.append((left, right))
        rows.append(dict(scenario=run["scenario"], appStartNs=run["appStartNs"], serial=serial,
                         trial=trial, name=name, startNs=start, drawNs=sample["drawNs"],
                         callbackNs=sample["callbackNs"], predictedNs=sample.get("predictedNs"), **parts,
                         busyAtInput=any(left <= start for left, _ in overlapping),
                         busyBeforeDraw=any(left < draw for left, _ in overlapping),
                         commitOverlapNs=sum(min(previous, right) - max(start, left)
                                             for left, right in overlapping),
                         commitIntervals=json.dumps(overlapping), **reader_timing(sample, parts),
                         **display_timing(sample)))
    if commits:
        check(any(r["trial"] >= 0 and r["busyBeforeDraw"] for r in rows), "no measured commit overlap")
        penultimate = next(r["startNs"] for r in rows if r["trial"] == run["rounds"] - 2)
        check(commits[0][0] < rows[1]["startNs"] and
              any(left < previous and right > penultimate for left, right in commits),
              "backfill did not span trials")
    return rows


def report(runs, smoke, require_targets):
    reference, seen = None, set()
    groups = defaultdict(list)
    launches = Counter()
    conditions = set()
    all_rows = []
    for run in runs:
        rows = validate(run, smoke)
        key = (run["build"], run["fixture"], run["os"], host_key(run["startHost"]), run["endpoint"])
        check(reference is None or key == reference, "mixed builds, fixtures, systems or window settings")
        reference = key
        check(run["appStartNs"] not in seen, "duplicate launch")
        seen.add(run["appStartNs"])
        mode = run["scenario"]
        launches[mode] += 1
        for host in (run["startHost"], run["endHost"]):
            if host["platform"] == "iOS Simulator":
                conditions.add("simulator")
            if host["thermalState"] or host["lowPower"]:
                conditions.add("thermal pressure or low power")
            if "unknown" in (host["machine"], host["processor"]):
                conditions.add("unknown hardware")
            if host["platform"] == "macOS" and (not host["load"] or host["load"][0] > host["cores"] / 2):
                conditions.add("high or missing load average")
        all_rows.extend(rows)
        for row in rows:
            if row["trial"] >= 0 or row["name"] == "storeToInbox":
                groups[mode, row["name"]].append(row)

    print("SMOKE ONLY" if smoke else "50,000 synthetic messages")
    endpoint = "Estimated display target"
    if reference[4] == "simulatorPresentation":
        observed = sum(row["visibleNs"] == row["callbackNs"] for row in all_rows)
        endpoint = f"Simulator presentation estimate ({observed}/{len(all_rows)} targets at or before callback)"
    print(endpoint + ", nearest-rank p95 in ms. No network or scan-out measurement.")
    print("Build", reference[0], "fixture", reference[1])
    print(reference[2], *reference[3])
    for run in runs:
        app = run["storeOpenNs"] - run["appStartNs"] + run["raw"][0]["visibleNs"]
        print(f'{run["scenario"]} {run["appStartNs"]}  app entry incl. copy {app/1e6:.3f} ms'
              f'  peak RSS {run["peakRSSBytes"]} bytes  pages {len(run["backfill"])}')
    if conditions:
        print("Host flags:", ", ".join(sorted(conditions)))
    print("scenario operation subset n", *(key[:-2] for key in PHASES))
    failures = []
    for (mode, name), rows in sorted(groups.items()):
        subsets = [("all", rows)]
        if mode == "sync":
            subsets += [("toTarget", [r for r in rows if r["commitOverlapNs"]]),
                        ("toDraw", [r for r in rows if r["busyBeforeDraw"]]),
                        ("atInput", [r for r in rows if r["busyAtInput"]])]
        for label, group in subsets:
            values = [p95(row[key] for row in group) for key in PHASES] if group else []
            print(mode, name, label, len(group), *(f"{x/1e6:.3f}" for x in values))
            if require_targets and name not in ("storeToInbox", "list.inbox") and label in ("all", "toDraw"):
                limit = 250 if name.startswith(("search.", "typed.")) else 100
                if len(group) < 100 or values[0] >= limit * 10**6:
                    failures.append(f"{mode} {name} {label}")
    if require_targets:
        check(not smoke and not conditions and min(launches["sync"], launches["idle"]) >= 5,
              "need at least five full launches per scenario on an unflagged host")
        check(not failures, "insufficient samples or estimated p95 at/above target: " + ", ".join(failures))
    return all_rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipts", type=Path, nargs="+")
    parser.add_argument("--smoke", action="store_true")
    parser.add_argument("--require-targets", action="store_true")
    parser.add_argument("--trials", type=Path, help="write trial-level CSV to a new path")
    args = parser.parse_args()
    try:
        runs = [json.loads(path.read_text(encoding="utf-8")) for path in args.receipts]
        rows = report(runs, args.smoke, args.require_targets)
        if args.trials:
            with args.trials.open("x", newline="", encoding="utf-8") as output:
                writer = csv.DictWriter(output, fieldnames=list(rows[0]))
                writer.writeheader()
                writer.writerows(rows)
    except (KeyError, ValueError, TypeError, AttributeError, OverflowError, OSError) as error:
        print("Invalid or insufficient benchmark evidence:", error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
