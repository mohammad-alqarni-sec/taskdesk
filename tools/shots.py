"""Takes the documentation pictures: python tools/shots.py [taskdesk.exe] [folder]"""

import datetime
import pathlib
import shutil
import sys
import tempfile

import capture
import driver
from ui_test import ROOT, settings

TASKS = {
    "todo": ["Buy milk", "Book the dentist", "Send invoice", "Back up photos"],
    "in-progress": ["Edit slides", "Read two chapters", "Plan trip", "Update budget"],
    "finish": ["Call the family", "Morning walk", "Water the plants"],
}


def day(offset, time=""):
    return f"{datetime.date.today() + datetime.timedelta(offset)} {time}".strip()


def seeded(exe, folder):
    app = driver.App(exe, folder)
    ids = {}
    for status, titles in TASKS.items():
        for t in titles:
            ids[t] = app.cli("add", t, "--status", status)["task"]["id"]
    app.cli("edit", ids["Buy milk"], "--pin", "--due", day(1, "18:00"), "--notes", "And bread, if it is fresh")
    app.cli("edit", ids["Send invoice"], "--priority", "high", "--due", day(2, "10:00"), "--project", "Work")
    app.cli("edit", ids["Edit slides"], "--priority", "high", "--due", day(5, "09:00"), "--project", "Work")
    app.cli("edit", ids["Plan trip"], "--due", day(3), "--reminder", day(2, "20:00"))
    app.cli("link", ids["Read two chapters"], "--url", "https://example.com/book")
    settings(app.folder, mode="on-top", hotkey="Ctrl+Alt+Shift+F12")
    return app, ids


def main():
    exe = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "target/release/taskdesk.exe")
    out = pathlib.Path(sys.argv[2] if len(sys.argv) > 2 else ROOT / "docs/images")
    out.mkdir(parents=True, exist_ok=True)
    base = pathlib.Path(tempfile.mkdtemp(prefix="taskdesk-shots-"))
    shutil.copyfile(exe, base / "taskdesk.exe")
    app, ids = seeded(base / "taskdesk.exe", base / "data")
    # A made-up home folder, so the pictures do not show which assistants this computer has.
    home = base / "home"
    for d in (".claude", ".codex", ".gemini/config", "AppData/Roaming", "AppData/Local"):
        (home / d).mkdir(parents=True)
    app.env.update(USERPROFILE=str(home), APPDATA=str(home / "AppData/Roaming"), LOCALAPPDATA=str(home / "AppData/Local"))
    app.start()
    try:
        app.wait(app.visible, 30)
        s = app.state()
        k = s["scale"]
        (x, y), (w, h) = s["origin"], s["size"]
        m = int(24 * k)
        box = (max(0, x - m), max(0, y - m), int(x + w * k + m), int(y + h * k + m))
        back = capture.Backdrop(box)
        try:
            back.shoot(app, out / "board.png")
            start, column = app.center(ids["Book the dentist"]), s["panels"][1]
            app.drag(start, ((column[0] + column[2]) // 2 - 60, column[1] + int(70 * k)), drop=False)
            back.shoot(app, out / "drag.png")
            app.send(driver.KEYDOWN, (0, 0), 0x1B)
            app.button("Collapse")
            bar = back.shoot(app, out / "collapsed.png")
            bar.crop((0, 0, bar.width // 2, int(90 * k))).save(out / "collapsed.png")
            app.button("Collapse")
        finally:
            back.close()
        back = capture.Backdrop((*box[:3], min(int(y + 700 * k), driver.u.GetSystemMetrics(1))))
        try:
            for button in ("Calendar", "Settings", "Search"):
                app.button(button)
                if button == "Settings":
                    app.flyout_click("Connect(Codex")
                back.shoot(app, out / f"{button.lower()}.png")
            app.flyout_click("Details(1)")
            back.shoot(app, out / "details.png")
        finally:
            back.close()
    finally:
        app.stop()
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
