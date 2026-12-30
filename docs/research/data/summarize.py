"""Recalculate the archived YouTube measurements with no network access."""

import argparse
import csv
import math
from collections import Counter, defaultdict
from pathlib import Path
from statistics import median


def read(path):
    with path.open(encoding="utf-8", newline="") as stream:
        return list(csv.DictReader(stream))


def stats(label, values, total, unit):
    times = sorted(values)
    threshold = 3000 if unit == "ms" else 3
    p95 = times[math.ceil(0.95 * len(times)) - 1]
    print(f"{label}  {len(times)}/{total}  <=3s {sum(t <= threshold for t in times)}"
          f"  median {median(times):g}  p95 {p95:g}  max {times[-1]:g} {unit}")


def playback(folder):
    runs = {r["run"]: r for r in read(folder / "desktop-playback.csv")}
    jumps = defaultdict(list)
    for row in read(folder / "desktop-seeks.csv"):
        key = row["run"]
        if key not in runs or int(row["step"]) != len(jumps[key]) + 1:
            raise ValueError(f"Unknown run or inconsistent step in {key}")
        jumps[key].append(row)

    totals = Counter()
    for name, run in runs.items():
        series = jumps[name]
        resumed = [float(s["resume_s"]) for s in series if s["ok"] == "1"]
        observed = sum(bool(s["observed_s"]) for s in series)
        counts = dict(seeks=len(series), resumed=len(resumed), continued=observed)
        for key, value in counts.items():
            if value != int(run[key]):
                raise ValueError(f"Inconsistent {key} for {name}")
        totals.update(counts)
        if run["outcome"] == "Весь тест":
            stats(name, resumed, len(series), "s")

    print("Runs", len(runs), "videos", len({r["video_id"] for r in runs.values()}),
          "outcomes", dict(Counter(r["outcome"] for r in runs.values())))
    print("Recorded seeks", dict(totals))


def starts(folder):
    cards = read(folder / "work-cards.csv")
    for cohort in ("reported", "extra"):
        part = [r for r in cards if r["cohort"] == cohort]
        for field in ("base_s", "six_exceptions_s"):
            stats(f"{cohort} {field}", [float(r[field]) for r in part if r[field]], len(part), "s")

    pairs = read(folder / "home-pairs.csv")
    for label in ("base", "skip_two", "skip_and_probes", "repeat"):
        part = [r for r in pairs if r["variant"] == label]
        times = [float(r["accepted_motion_s"]) for r in part if r["outcome"] == "ok"]
        stats(label, times, len(part), "s")

    all_runs = read(folder / "home-starts.csv")
    desktop = [r for r in all_runs if r["series"] == "desktop"]
    for label in ("desktop", "cudy-before", "cudy-after1", "cudy-after2",
                  "cudy-after3", "cudy-after"):
        part = [r for r in all_runs if r["series"].startswith(label)]
        stats(label, [int(r["motion_ms"]) for r in part if r["motion_ms"]], len(part), "ms")
        print("  With HTTP 200", sum(int(r["http200"]) > 0 for r in part))
    print("Heights", dict(Counter(int(r["height"]) for r in desktop)))
    print("Network events", {k: sum(int(r[k]) for r in desktop)
                             for k in ("http403", "reset", "dns_error")})


def android(folder):
    rows = read(folder / "youtube-interrupted-1227.csv")
    for scenario in ("single_interrupted_response", "normal"):
        part = [r for r in rows if r["scenario"] == scenario]
        for mode in ("release_logic", "partial_record_guard"):
            first = median(int(r[f"{mode}_first_frame_ms"]) for r in part)
            gap = median(int(r[f"{mode}_gap_ms"]) for r in part)
            pauses = sum(int(r[f"{mode}_max_frame_interval_ms"]) > 1000 for r in part)
            print(scenario, mode, "median first frame, ms", first, "median gap, ms", gap,
                  "pauses >1s", f"{pauses}/{len(part)}")
    edges = read(folder / "youtube-edges-1227.csv")
    for label in ("default", "open", "group"):
        probes = [r for r in edges if r["mode"] == label]
        print(label, "hosts", len({r["host"] for r in probes}),
              "probes", dict(Counter(r["result"] for r in probes)))


def home_wifi(root):
    groups = defaultdict(list)
    for row in read(root / "home-wifi-47.csv"):
        groups[row["series"], row["variant"]].append(row)
    for (series, variant), rows in groups.items():
        times = [int(r["elapsed_ms"]) for r in rows if r["http_status"] == "204"]
        timeouts = Counter(r["timeout_phase"] for r in rows if r["timeout_phase"])
        print("home-wifi", series, variant, "HTTP 204", f"{len(times)}/{len(rows)}",
              "median ms", median(times) if times else "-", "timeouts", dict(timeouts))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--android", type=Path, help="Local V2DPI-Android checkout")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent
    playback(root)
    starts(root)
    home_wifi(root)
    if args.android:
        android(args.android / "docs" / "results")
