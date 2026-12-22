"""Measures memory, CPU and timing of a release build: python tools/measure.py [taskdesk.exe] [out.json]

A small window of this script plays the part of "another application". The monitor is told to show
and hide through the same messages it uses itself, so the user's windows are not switched. About
one minute; close heavy programs first for steadier times.
"""

import json
import pathlib
import shutil
import statistics
import sys
import tempfile
import time

import driver
from ui_test import ROOT, settings


def low():
    """Is Windows signalling low memory right now?"""
    driver.k.CreateMemoryResourceNotification.restype = driver.wt.HANDLE
    h, state = driver.wt.HANDLE(driver.k.CreateMemoryResourceNotification(0)), driver.wt.BOOL()
    driver.k.QueryMemoryResourceNotification(h, driver.ctypes.byref(state))
    driver.k.CloseHandle(h)
    return bool(state.value)


def middle(values):
    return {"median_ms": round(statistics.median(values), 1), "worst_ms": round(max(values), 1), "runs": len(values)}


def main():
    exe = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "target/release/taskdesk.exe")
    base = pathlib.Path(tempfile.mkdtemp(prefix="taskdesk-perf-"))
    shutil.copyfile(exe, base / "taskdesk.exe")
    app = driver.App(base / "taskdesk.exe", base / "data")
    ops = [
        {"op": "add_task", "title": f"مهمة تجريبية رقم {i}" if i % 2 else f"Sample task number {i}",
         "status": ("todo", "in-progress", "finish")[i % 3]}
        for i in range(24)
    ]
    (base / "ops.json").write_text(json.dumps(ops), encoding="utf8")
    app.cli("apply", base / "ops.json")
    # On top: the test must not depend on which window the user is working in.
    settings(app.folder, mode="on-top", hotkey="Ctrl+Alt+Shift+F11")
    class Report(dict):
        def __setitem__(self, key, value):
            super().__setitem__(key, value)
            print(key, json.dumps(value), flush=True)

    out = Report()
    out["system_low_on_memory"] = low()
    # How long the system needs to start its smallest program: shows how busy the computer is.
    starts = []
    for _ in range(5):
        t = time.perf_counter()
        driver.subprocess.run(["hostname.exe"], capture_output=True)
        starts.append((time.perf_counter() - t) * 1000)
    out["reference_process_start"] = middle(starts)
    out["exe_mib"] = round(exe.stat().st_size / 1048576, 2)
    try:
        t = time.perf_counter()
        app.start()
        app.wait(app.visible, 20)
        out["first_start_ms"] = round((time.perf_counter() - t) * 1000, 1)
        time.sleep(6)
        ui, monitor = app.pid(), app.pid("Monitor")
        out["visible"] = {"ui": driver.measure(ui), "monitor": driver.measure(monitor)}

        a, b, t = driver.measure(ui), driver.measure(monitor), time.perf_counter()
        time.sleep(10)
        c, d, s = driver.measure(ui), driver.measure(monitor), time.perf_counter() - t
        out["idle_cpu_percent_of_one_core"] = {
            "ui": round((c["cpu_s"] - a["cpu_s"]) / s * 100, 3), "monitor": round((d["cpu_s"] - b["cpu_s"]) / s * 100, 3),
        }

        w, warm, handle = app.window(), [], driver.open_process(ui)
        for _ in range(100):
            driver.u.SendMessageW(w, driver.HIDE, 0, 0)
            t = time.perf_counter()
            driver.u.SendMessageW(w, driver.SHOW, 1, 0)
            if not app.visible():
                time.sleep(0.5)
                raise RuntimeError(f"the UI ended after show {len(warm)}, exit code {driver.exit_code(handle)}")
            warm.append((time.perf_counter() - t) * 1000)
        out["warm_return"] = middle(warm)

        # A return after the tasks changed while the board was hidden: everything is drawn again.
        changed = []
        for i in range(20):
            driver.u.SendMessageW(w, driver.HIDE, 0, 0)
            app.cli("edit", 1, f"Changed while hidden {i}")
            if i % 2:
                app.cli("add", f"New while hidden {i}")
            t = time.perf_counter()
            driver.u.SendMessageW(w, driver.SHOW, 1, 0)
            changed.append((time.perf_counter() - t) * 1000)
        out["warm_return_after_changes"] = middle(changed)
        time.sleep(1)
        out["after_100_switches"] = {"ui": driver.measure(ui), "monitor": driver.measure(monitor)}
        driver.u.SendMessageW(w, driver.HIDE, 0, 0)
        time.sleep(1)
        out["hidden_before_timeout"] = {"ui": driver.measure(ui), "monitor": driver.measure(monitor)}

        cold = []
        for _ in range(5):
            driver.u.PostMessageW(app.window(), driver.EXIT, 0, 0)
            app.wait(lambda: app.pid() != ui, 10)
            # In this mode the monitor starts a new UI at once: from exit to visible again.
            t = time.perf_counter()
            app.wait(app.visible, 20)
            cold.append((time.perf_counter() - t) * 1000)
            ui = app.pid()
            time.sleep(0.3)
        out["cold_return"] = middle(cold)

        # Monitor alone, as after the hidden timeout.
        time.sleep(2)  # A board that was just opened on request is not hidden for 1.5 seconds.
        settings(app.folder, mode="desktop", hidden_timeout_ms=0)
        monitor_window = app.window("Monitor")
        driver.u.PostMessageW(monitor_window, driver.SETTINGS_CHANGED, 0, 0)
        try:
            app.wait(lambda: not app.window(), 6)
            time.sleep(1)
            out["hidden"] = {"monitor": driver.measure(app.pid("Monitor")), "ui_processes": 0}
        except TimeoutError:
            out["hidden"] = "not measured: the widget stayed, see the log"
            print((pathlib.Path(app.folder) / "test-log.txt").read_text(encoding="utf8"))
    finally:
        app.stop()
    out["after_exit"] = {"processes": sum(app.pid(r) is not None for r in ("Monitor", "Widget", "QuickAdd"))}
    if len(sys.argv) > 2:
        pathlib.Path(sys.argv[2]).write_text(json.dumps(out, indent=2), encoding="utf8")
    shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
