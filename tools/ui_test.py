"""Checks the real widget end to end: python tools/ui_test.py [path to taskdesk.exe] [group ...]

Runs a copy in a temporary folder with its own data. Uses window messages, so the user's mouse,
keyboard focus and tasks are left alone. Always-on-top mode keeps the widget on screen meanwhile.
"""

import json
import pathlib
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import traceback

import driver
from driver import DOWN, MOVE, UP, RUP, KEYDOWN, SETTEXT, u, wt, lparam

ROOT = pathlib.Path(__file__).resolve().parent.parent
results = []


def check(name, ok, detail=""):
    results.append((name, bool(ok)))
    print(("ok    " if ok else "FAIL  ") + name + (f"   {detail}" if detail != "" and not ok else ""), flush=True)


def settings(folder, **values):
    with sqlite3.connect(pathlib.Path(folder) / "taskdesk.db") as db:
        for k, v in values.items():
            db.execute("INSERT OR REPLACE INTO settings VALUES(?, ?)", (k, json.dumps(v)))
    db.close()


def new_app(exe, base, name, **values):
    app = driver.App(exe, base / name)
    app.cli("list")
    # A shortcut of its own, so the test does not compete with an installed TaskDesk.
    settings(app.folder, mode="on-top", hotkey="Ctrl+Alt+Shift+F11", **values)
    return app


def type_in(app, text):
    """Fills the title editor and presses a key in it."""
    editor = app.wait(lambda: next(iter(app.panels()), None), 3, "title editor")
    edit = u.FindWindowExW(wt.HWND(editor), None, "EDIT", None)
    driver.ctypes.windll.user32.SendMessageW(wt.HWND(edit), SETTEXT, 0, driver.ctypes.c_wchar_p(text))
    return edit


def press(hwnd, vk):
    u.PostMessageW(hwnd, KEYDOWN, vk, 0)


def answer(app, act, button):
    """Runs an action that opens a message box, reads it and presses one of its buttons."""
    from threading import Thread

    pid = app.pid()
    Thread(target=act, daemon=True).start()

    def dialog():
        w = None
        while w := u.FindWindowExW(None, w, "#32770", None):
            if driver.pid_of(w) == pid:
                return w

    w = app.wait(dialog, 10, "message box")
    text = driver.ctypes.create_unicode_buffer(1000)

    def read():
        label, found = None, ""
        while label := u.FindWindowExW(wt.HWND(w), wt.HWND(label), "Static", None):
            u.SendMessageW(label, 0x0D, 1000, driver.ctypes.addressof(text))
            found = text.value or found
        return found

    # The window exists a moment before its text does.
    found = app.wait(read, 5, "message text")
    u.PostMessageW(w, 0x111, button, 0)
    app.wait(lambda: not dialog(), 5, "message box closes")
    return found


def titles(app, status):
    return [r["title"] for r in app.state()["rows"] if r["status"] == status]


def task(app, i):
    return app.cli("get", i)["task"]


def board(exe, base):
    app = new_app(exe, base, "board")
    for t in ["Organize files", "Buy groceries", "شراء البقالة", "2 مهمتان مختلطتان مع PDF", "Review notes"]:
        app.cli("add", t)
    app.cli("edit", 1, "--notes", "keep me")
    app.cli("link", 1, "--url", "https://example.com")
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        s = app.state()
        check("three columns in order", [r["id"] for r in s["rows"]] and len(s["panels"]) == 3)
        l, r = s["panels"][0][0], s["panels"][2][2]
        check("panels share one top edge", len({p[1] for p in s["panels"]}) == 1 and l < r)
        check("no taskbar button", not u.GetWindowLongW(app.window(), -20) & 0x40000)
        en, ar, mixed = app.row(2), app.row(3), app.row(4)
        mid = lambda x: (x["rect"][0] + x["rect"][2]) / 2
        check("English: circle at the right", en["check"][0] > mid(en))
        check("Arabic: circle in the same place", ar["check"][0] == en["check"][0])
        check("mixed text: circle in the same place", mixed["check"][0] == en["check"][0])

        # All six transitions with the same task, which must stay the same task.
        before = task(app, 1)
        col = lambda i: (lambda p: ((p[0] + p[2]) // 2, p[1] + int(60 * s["scale"])))(app.state()["panels"][i])
        for name, i, status in [
            ("To Do to In Progress", 1, "in-progress"), ("In Progress to Finish", 2, "finish"),
            ("Finish to In Progress", 1, "in-progress"), ("In Progress to To Do", 0, "todo"),
            ("To Do to Finish", 2, "finish"), ("Finish to To Do", 0, "todo"),
        ]:
            app.drag(app.center(1), col(i))
            check(f"drag {name}", task(app, 1)["status"] == status, task(app, 1)["status"])
        after = task(app, 1)
        same = lambda t: [t[k] for k in ("id", "title", "notes", "links", "priority", "created_at", "project")]
        check("dragging keeps id, notes, links and dates", same(before) == same(after))
        check("no copies were made", app.cli("list")["count"] == 5)

        order = titles(app, "todo")
        first, last = app.row(app.state()["rows"][0]["id"]), app.state()["rows"][-1]
        l, t, r, b = last["rect"]
        app.drag(app.center(first["id"]), ((l + r) // 2, b - 2))
        check("reorder inside a column", titles(app, "todo") == order[1:] + order[:1], titles(app, "todo"))

        kept = titles(app, "todo")
        app.drag(app.center(2), (s["panels"][2][2] + 400, s["panels"][2][3] + 300))
        check("dropping outside changes nothing", titles(app, "todo") == kept)
        app.drag(app.center(2), col(1), drop=False)
        app.send(KEYDOWN, (0, 0), 0x1B)
        app.send(UP, col(1))
        check("Esc cancels a drag", titles(app, "todo") == kept)
        app.drag(app.center(2), col(1), drop=False)
        app.cli("edit", 2, "Buy groceries today")
        app.send(UP, col(1))
        check("a change from outside during a drag is kept", task(app, 2)["title"] == "Buy groceries today")

        app.click(app.row(5)["check"])
        check("circle finishes a task", task(app, 5)["status"] == "finish")
        app.click(app.row(5)["check"])
        check("circle reopens it where it was", task(app, 5)["status"] == "todo")
        app.send(KEYDOWN, (0, 0), 0x73)

        app.button("Add")
        edit = type_in(app, "مهمة جديدة من اللوحة")
        press(edit, 0x0D)
        app.wait(lambda: app.cli("list")["count"] == 6, 3, "new task")
        check("Add task saves on Enter", "مهمة جديدة من اللوحة" in titles(app, "todo"))
        if app.state()["editing"]:
            press(type_in(app, "discard me"), 0x1B)
            app.wait(lambda: not app.state()["editing"], 3, "editor closed")
        check("Esc discards the text", app.cli("list")["count"] == 6)
        app.send(driver.DOUBLE, app.center(5))
        press(type_in(app, "Review the notes"), 0x0D)
        app.wait(lambda: task(app, 5)["title"] == "Review the notes", 3, "renamed")
        check("double click renames", True)

        app.cli("add", "From outside", "--source", "codex")
        app.wait(lambda: "From outside" in titles(app, "todo"), 2, "refresh")
        check("an outside change appears by itself", True)

        origin = app.state()["origin"]
        t = app.state()["toolbar"]
        x = (t[0] + t[2]) // 2
        app.drag((x, (t[1] + t[3]) // 2), (x + 300, (t[1] + t[3]) // 2 + 220))
        moved = app.state()
        check("toolbar moves the whole group", (moved["origin"][0] - origin[0], moved["origin"][1] - origin[1]) == (300, 220),
              (origin, moved["origin"]))
        gaps = lambda st: [st["panels"][i + 1][0] - st["panels"][i][2] for i in (0, 1)]
        check("panels stay together", gaps(moved) == gaps(s))
        app.button("Collapse")
        c = app.state()
        check("collapse leaves only the toolbar", not c["rows"] and c["size"][1] < moved["size"][1])
        app.button("Collapse")
        check("expand restores the board", len(app.state()["rows"]) == len(moved["rows"]))
        app.stop()
        app.start()
        app.wait(app.visible, 40, "second start")
        check("position survives a restart", app.state()["origin"] == moved["origin"], app.state()["origin"])
        check("tasks survive a restart", len(app.state()["rows"]) == len(moved["rows"]))
        app.stop()
        check("exit leaves no process", app.pid("Monitor") is None and app.pid() is None)
    finally:
        try:
            app.stop()
        except TimeoutError:
            pass


def panels(exe, base):
    app = new_app(exe, base, "panels")
    app.cli("add", "Quarterly report", "--project", "Work", "--due", "2027-01-10 14:00")
    app.cli("add", "مراجعة التقرير", "--notes", "ملاحظة عربية")
    app.cli("add", "Old task")
    app.cli("finish", 3)
    app.cli("archive", 3)
    app.cli("add", "Unwanted")
    app.cli("delete", 4)
    app.start()
    kind = lambda: (app.state()["flyout"] or {}).get("kind")
    acts = lambda: [h["act"] for h in app.state()["flyout"]["hits"]]
    try:
        app.wait(app.visible, 40, "widget on screen")
        app.button("Search")
        check("Search opens", kind() == "Search")
        check("its text field is on screen", app.field("Search")["shown"])
        app.field("Search", "التقرير")
        check("search finds Arabic text", "Reveal(2)" in acts() and "Reveal(1)" not in acts())
        app.field("Search", "")
        app.flyout_click("Filter(2)")
        check("archive list", "Restore(3)" in acts())
        app.flyout_click("Restore(3)")
        check("restore from the archive", task(app, 3)["archived_at"] is None and task(app, 3)["status"] != "finish")
        app.flyout_click("Filter(3)")
        check("trash offers permanent deletion to the user only", any(a.startswith("AskPurge") for a in acts()))
        app.flyout_click("Restore(4)")
        check("restore from the trash", task(app, 4)["deleted_at"] is None)

        app.button("Calendar")
        check("Calendar opens", kind() == "Calendar")
        app.flyout_click("Month(1)")
        app.flyout_click("Day(2027, 1, 10)")
        check("a day lists its tasks", "Reveal(1)" in acts())
        app.field("DayTask", "Added on a day")
        app.flyout_click("AddOnDay")
        found = app.cli("search", "Added on a day")["tasks"]
        check("add on a chosen day", found and found[0]["due_at"], found)

        app.button("Bell")
        check("Notifications open", kind() == "Reminders" and "Reveal(1)" in acts())

        app.button("Settings")
        check("Settings open", kind() == "Settings")
        width = app.state()["panels"][2][2] - app.state()["panels"][0][0]
        app.flyout_click("Step(Width, 1)")
        check("width changes at once", app.state()["panels"][2][2] - app.state()["panels"][0][0] > width)
        app.flyout_click("Flag(Locked)")
        o = app.state()["origin"]
        t = app.state()["toolbar"]
        mid = ((t[0] + t[2]) // 2, (t[1] + t[3]) // 2)
        app.drag(mid, (mid[0] + 200, mid[1] + 100))
        check("lock stops the group", app.state()["origin"] == o)
        app.drag(app.center(1), ((lambda p: ((p[0] + p[2]) // 2, p[1] + 150))(app.state()["panels"][1])))
        check("lock still allows moving tasks", task(app, 1)["status"] == "in-progress")

        app.send(RUP, (0, 0))  # nothing there: must not open a menu
        w = app.window()
        app.send(MOVE, app.center(2))
        app.click(app.center(2))
        u.SendMessageW(w, KEYDOWN, 0x71, 0)  # F2
        press(type_in(app, "مراجعة التقرير النهائي"), 0x0D)
        app.wait(lambda: task(app, 2)["title"] == "مراجعة التقرير النهائي", 3, "F2 rename")
        check("F2 renames the selected task", True)

        app.button("Search")
        app.flyout_click("Filter(1)")
        app.flyout_click("Details(1)")
        check("Details open", kind() == "Details" and app.field("Title")["text"] == "Quarterly report" and app.field("Title")["shown"])
        app.field("Notes", "First line\r\nسطر ثان")
        app.field("Url", "example.com/report")
        app.flyout_click("FormAddUrl")
        app.flyout_click("FormPriority(High)")
        app.cli("edit", 1, "--project", "Finance", "--source", "codex")
        app.flyout_click("FormSave")
        d = task(app, 1)
        check("details are saved", d["notes"] == "First line\nسطر ثان" and d["priority"] == "high", d)
        check("a field changed elsewhere survives", d["project"] == "Finance", d["project"])
        check("a typed address becomes a link", d["links"] and d["links"][0]["target"].endswith("example.com/report"))
    finally:
        app.stop()


def assistants(exe, base):
    """The switches that connect AI assistants, on made-up settings files in a made-up home folder."""
    home = base / "home مجلد"
    roaming, local = home / "AppData/Roaming", home / "AppData/Local"
    app_config = local / "Claude-Data/claude_test/claude_desktop_config.json"
    files = {
        home / ".claude.json": '{\n  "cost": 1.10e-7,\n  "mcpServers": {\n    "other": {"command": "x", "env": {"KEY": "keep"}}\n  },\n  "z": [1,2]\n}\n',
        home / ".codex/config.toml": '# mine\nmodel = "m"   # why\n\n[mcp_servers.other]\ncommand = "npx"\n',
        home / ".gemini/config/mcp_config.json": '{"mcpServers": {}}',
        app_config: '{ // not plain JSON\n}',
    }
    for f, text in files.items():
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_bytes(text.encode("utf8"))
    roaming.mkdir(parents=True)
    (home / ".cursor").mkdir()
    app = new_app(exe, base, "assistants")
    app.env.update(USERPROFILE=str(home), APPDATA=str(roaming), LOCALAPPDATA=str(local))
    for name in ("CODEX_HOME", "CLAUDE_CONFIG_DIR"):
        app.env.pop(name, None)
    app.start()
    acts = lambda: [h["act"] for h in app.state()["flyout"]["hits"] if h["act"].startswith("Connect")]
    read = lambda name: (home / name).read_text(encoding="utf8")

    def click(act):
        """Scrolls the panel until the control is inside it, then clicks it."""
        f = app.state()["flyout"]
        top = next(h["rect"][1] for h in f["hits"] if h["act"].startswith(act))
        if top > (f["rect"][3] - f["rect"][1]) * 0.8:
            for _ in range(3):
                u.SendMessageW(f["hwnd"], 0x20A, (-120 & 0xFFFF) << 16, 0)
        app.flyout_click(act)

    try:
        app.wait(app.visible, 40, "widget on screen")
        app.button("Settings")
        found = [f"Connect({n}, true)" for n in ("ClaudeCode", "ClaudeApp", "Codex", "Antigravity", "Cursor")]
        check("only assistants on this computer are offered", acts() == ["ConnectAll", *found], acts())
        click("Connect(Codex")
        app.wait(lambda: "Connect(Codex, false)" in acts(), 5, "Codex switch on")
        check("one click connects Codex", "[mcp_servers.taskdesk]" in read(".codex/config.toml"))
        check("the rest of its settings stay as written", read(".codex/config.toml").startswith(files[home / ".codex/config.toml"]))
        check("the others are untouched", all(f.read_bytes() == t.encode("utf8") for f, t in files.items() if f.name != "config.toml"))
        click("Connect(Codex")
        app.wait(lambda: "Connect(Codex, true)" in acts(), 5, "Codex switch off")
        check("a second click disconnects and restores the file", read(".codex/config.toml") == files[home / ".codex/config.toml"])

        text = answer(app, lambda: click("ConnectAll"), 2)
        check("a file that is not understood is reported by name", "Claude app" in text, text)
        app.wait(lambda: "Connect(Cursor, false)" in acts(), 15, "all connected")
        on = [f"Connect({n}, false)" for n in ("ClaudeCode", "Codex", "Antigravity", "Cursor")]
        check("Connect all connects every readable one", all(a in acts() for a in on), acts())
        check("a file that is not understood stays as it was", app_config.read_bytes() == files[app_config].encode("utf8"))
        claude = read(".claude.json")
        entry = json.loads(claude)["mcpServers"]["taskdesk"]
        check("the entry starts this program", entry == {"type": "stdio", "command": app.exe, "args": ["mcp"]}, entry)
        check("Claude Code keeps its other settings", '"cost": 1.10e-7' in claude and '"KEY": "keep"' in claude and '"z": [1,2]' in claude)

        def message(i, method, params):
            return json.dumps({"jsonrpc": "2.0", "id": i, "method": method, "params": params}) + "\n"

        hello = {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "codex", "version": "1"}}
        asks = message(1, "initialize", hello) + message(2, "tools/call", {"name": "add_task", "arguments": {"title": "From an assistant"}})
        r = subprocess.run([entry["command"], *entry["args"]], env=app.env, input=asks.encode(), capture_output=True, timeout=30)
        check("the saved entry really adds a task", titles(app, "todo") == ["From an assistant"], r.stdout[-200:])
        app.wait(lambda: any(x["id"] == 1 for x in app.state()["rows"]), 5, "the task on the board")
        check("the open board shows it", True)
        check("no temporary files are left", not [p for p in home.rglob("*.tmp")])
    finally:
        app.stop()


def large(exe, base):
    app = new_app(exe, base, "large")
    ops = [{"op": "add_task", "title": f"مهمة رقم {i}" if i % 2 else f"Task number {i}"} for i in range(400)]
    path = base / "ops.json"
    path.write_text(json.dumps(ops), encoding="utf8")
    app.cli("apply", str(path))
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        s = app.state()
        n = len([r for r in s["rows"]])
        check("400 tasks: the list is limited and scrolls", 0 < n <= 12, n)
        x, y = app.center(s["rows"][0]["id"])
        u.SendMessageW(app.window(), 0x20A, (-1200 & 0xFFFF) << 16, lparam(x, y))
        check("wheel scrolls", app.state()["rows"][0]["id"] != s["rows"][0]["id"])
        r = app.state()["rows"][2]
        l, t, right, _ = app.state()["panels"][1]
        start, end = app.center(r["id"]), ((l + right) // 2, t + 150)
        app.drag(start, end, drop=False)
        # A stray movement before the button is released must not change where the task lands.
        app.send(MOVE, start, 1)
        app.send(UP, end)
        check("drag from a scrolled list", task(app, r["id"])["status"] == "in-progress", task(app, r["id"])["status"])
    finally:
        app.stop()


def acceptance(exe, base):
    """Acceptance items that need their exact numbers and steps."""
    app = new_app(exe, base, "acceptance")
    for i in range(10):
        app.cli("add", f"Task {i}", "--status", "todo" if i < 2 else "in-progress" if i < 8 else "finish")
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        count = lambda st: [sum(r["status"] == k for r in st["rows"]) for k in ("todo", "in-progress", "finish")]
        height = lambda st: [b - t for _, t, _, b in st["panels"]]
        s = app.state()
        a = height(s)
        check("2-6-2: only the middle column is taller", count(s) == [2, 6, 2] and a[0] == a[2] < a[1], (count(s), a))
        p = s["panels"][2]
        app.drag(app.center(3), ((p[0] + p[2]) // 2, p[3] - 4))
        s = app.state()
        b = height(s)
        check("2-5-3: heights follow the move", count(s) == [2, 5, 3] and b[0] == a[0] and b[1] < a[1] and b[2] > a[2], (count(s), b))

        english = app.row(1)["check"]
        app.cli("edit", 1, "مهمة صارت عربية")
        app.wait(lambda: app.row(1)["title"] == "مهمة صارت عربية", 3, "Arabic title")
        check("English to Arabic keeps the circle in place", app.row(1)["check"] == english)
        app.cli("edit", 1, "English again")
        app.wait(lambda: app.row(1)["title"] == "English again", 3, "English title")
        check("and back", app.row(1)["check"] == english)

        rows = [(r["id"], r["status"]) for r in s["rows"]]
        gaps = lambda st: [st["panels"][i + 1][0] - st["panels"][i][2] for i in (0, 1)]
        for i in range(3):
            st = app.state()
            l, t, r, _ = st["panels"][i]
            at = ((l + r) // 2, t + int(18 * st["scale"]))
            app.drag(at, (at[0] + 420, at[1] + 260))
            now = app.state()
            moved = now["origin"][0] > st["origin"][0] or now["origin"][1] > st["origin"][1]
            check(f"heading {i + 1} moves the group", moved and gaps(now) == gaps(st), (st["origin"], now["origin"]))
        place = app.state()["origin"]
        app.stop()
        app.start()
        app.wait(app.visible, 40, "second start")
        now = app.state()
        check("place and tasks are the same after a restart", now["origin"] == place and
              [(r["id"], r["status"]) for r in now["rows"]] == rows, (place, now["origin"]))
    finally:
        app.stop()


def screens(exe, base):
    """Two and three screens of different scale. The program is told about them by a test file, so
    placement, scaling and drawing are real, but the hardware and Windows' own part are not."""
    one, two = ["TEST-1", [0, 0, 1920, 2080], 192], ["TEST-2", [1920, 0, 3840, 2080], 120]
    three = ["TEST-3", [-1920, 0, 0, 1080], 96]
    app = new_app(exe, base, "screens")
    for i in range(6):
        app.cli("add", f"مهمة {i}" if i % 2 else f"Task {i}")
    plug = lambda *s: (pathlib.Path(app.folder) / "test-screens.json").write_text(json.dumps(s), encoding="utf8")
    where = lambda st: (st["scale"], st["origin"], st["size"])

    def inside(st, screen):
        (l, t, r, b), (x, y) = screen[1], st["origin"]
        right, bottom = st["panels"][2][2], max(p[3] for p in st["panels"])
        return l <= x and t <= y and right <= r + 1 and bottom <= b + 1

    def grab(to):
        l, t, r, b = app.state()["toolbar"]
        app.drag(((l + r) // 2, (t + b) // 2), to)
        return app.state()

    plug(one, two)
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        s = app.state()
        ids = [r["id"] for r in s["rows"]]
        check("starts on the first screen at 200 %", s["scale"] == 2.0 and inside(s, one), where(s))
        s = grab((2900, 500))
        check("dropped on the second screen it takes 125 %", s["scale"] == 1.25 and inside(s, two), where(s))
        app.click(app.row(1)["check"])
        check("a click still finds its circle there", task(app, 1)["status"] == "finish")
        app.click(app.row(1)["check"])
        place = app.state()["origin"]
        app.stop()
        app.start()
        app.wait(app.visible, 40, "second start")
        check("the second screen is remembered", app.state()["origin"] == place, where(app.state()))

        plug(one)
        u.SendMessageW(app.window(), 0x7E, 32, 0)
        s = app.state()
        check("unplugging brings the group to the remaining screen", s["scale"] == 2.0 and inside(s, one), where(s))
        check("no task is lost", sorted(r["id"] for r in s["rows"]) == sorted(ids))
        plug(one, two)
        u.SendMessageW(app.window(), 0x7E, 32, 0)
        s = app.state()
        check("plugging it in again returns the group", s["origin"] == place and s["scale"] == 1.25, where(s))
        two[2] = 168
        plug(one, two)
        # WM_DPICHANGED carries a pointer and cannot be sent from outside; this shares its handler.
        u.SendMessageW(app.window(), 0x7E, 32, 0)
        s = app.state()
        check("a new scale applies at once", s["scale"] == 1.75 and inside(s, two), where(s))
        plug(one, two, three)
        s = grab((-900, 300))
        check("a screen left of the first one works", s["scale"] == 1.0 and inside(s, three) and s["origin"][0] < 0, where(s))
    finally:
        app.stop()


def recovery(exe, base):
    """Damaged imports, backups and links must never cost a task."""
    app = driver.App(exe, base / "recovery")
    folder = base / "مجلد المستندات"
    folder.mkdir()
    app.cli("add", "شراء البقالة", "--path", folder)
    app.cli("add", "Second", "--path", base / "missing.html")
    link = task(app, 1)["links"][0]["target"]
    check("an Arabic path is kept as it is", link == str(folder), link)
    good = base / "good.json"
    app.cli("export", "--output", good)
    app.cli("backup")
    before = app.cli("list")["tasks"]
    text = good.read_text(encoding="utf8")
    for name, bad in (("cut off", text[: len(text) // 2]), ("empty", ""), ("from elsewhere", '{"tasks": 5}')):
        (base / "bad.json").write_text(bad, encoding="utf8")
        r = driver.subprocess.run([app.exe, "import", str(base / "bad.json"), "--json"], env=app.env, capture_output=True)
        check(f"an import that is {name} is refused and changes nothing", r.returncode and app.cli("list")["tasks"] == before, r.stdout)
    app.cli("delete", 1)
    app.cli("edit", 2, "Changed later")
    settings(app.folder, mode="on-top", hotkey="Ctrl+Alt+Shift+F11")
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        app.button("Settings")
        app.flyout_click("ShowBackups")
        text = answer(app, lambda: app.flyout_click("AskRestoreBackup"), 6)
        check("restoring a backup asks first", "backup" in text.lower(), text)
        same = lambda tasks: [(t["id"], t["title"], [l["target"] for l in t["links"]]) for t in tasks]
        app.wait(lambda: same(app.cli("list")["tasks"]) == same(before), 5, "restored tasks")
        check("a good backup brings everything back", sorted(r["id"] for r in app.state()["rows"]) == [1, 2])
        if app.state()["flyout"]:
            app.button("Settings")
        text = answer(app, lambda: app.click(app.row(2)["link"]), 7)
        check("a link to a missing file says so and offers a new place", "missing.html" in text and "new location" in text, text)
        check("the task keeps its link", task(app, 2)["links"])
    finally:
        app.stop()


def clicks(exe, base):
    """Which window Windows would give a click to, at places in and around the panels."""
    app = new_app(exe, base, "clicks")
    for i in range(4):
        app.cli("add", f"Task {i}")
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        s = app.state()
        a, b, c = s["panels"]
        u.WindowFromPoint.argtypes, u.WindowFromPoint.restype = [wt.POINT], wt.HWND
        ours = lambda x, y: u.WindowFromPoint(wt.POINT(int(x), int(y))) == app.window()
        check("a panel takes clicks", ours((a[0] + a[2]) / 2, a[1] + 20))
        check("the toolbar takes clicks", ours(s["toolbar"][0] + 20, (s["toolbar"][1] + s["toolbar"][3]) / 2))
        check("the gap between panels lets them through", not ours((a[2] + b[0]) / 2, a[1] + 40))
        check("the gap under the toolbar lets them through", not ours(a[0] + 60, (s["toolbar"][3] + a[1]) / 2))
        check("the space under a short panel lets them through", b[3] < a[3] and not ours((b[0] + b[2]) / 2, b[3] + 12))
        check("the shadow lets them through", not ours((a[0] + a[2]) / 2, a[3] + 6))
        check("a rounded corner lets them through", not ours(a[0] + 1, a[1] + 1))
        settings(app.folder, click_through=True)
        u.SendMessageW(app.window(), driver.SETTINGS_CHANGED, 0, 0)
        check("click-through mode passes everything", not ours((a[0] + a[2]) / 2, a[1] + 20))
    finally:
        app.stop()


def damaged(exe, base):
    app = driver.App(exe, base / "damaged")
    app.cli("add", "precious")
    app.cli("backup")
    db = pathlib.Path(app.folder) / "taskdesk.db"
    for f in pathlib.Path(app.folder).glob("taskdesk.db-*"):
        f.unlink()
    db.write_bytes(b"not a database" * 400)
    r = driver.subprocess.run([app.exe, "list", "--json"], env=app.env, capture_output=True)
    check("a damaged database is reported, not replaced", r.returncode == 7 and db.read_bytes()[:3] == b"not", r.stdout)


def main():
    exe = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "target/release/taskdesk.exe")
    only = sys.argv[2:]
    base = pathlib.Path(tempfile.mkdtemp(prefix="taskdesk-ui-"))
    copy = base / "taskdesk.exe"
    shutil.copyfile(exe, copy)
    for test in (board, panels, assistants, acceptance, screens, clicks, large, recovery, damaged):
        if only and test.__name__ not in only:
            continue
        print(f"-- {test.__name__}", flush=True)
        try:
            test(copy, base)
        except Exception:
            traceback.print_exc()
            check(f"{test.__name__} finished", False)
    failed = [n for n, ok in results if not ok]
    print(f"\n{len(results) - len(failed)} passed, {len(failed)} failed")
    shutil.rmtree(base, ignore_errors=True)
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
