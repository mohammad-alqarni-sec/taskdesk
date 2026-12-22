"""Checks starting, hiding, ending and coming back: python tools/lifecycle_test.py [exe] [quiet|desktop|real]

`quiet` uses window messages only and does not disturb the user. Lock, sleep and an Explorer
restart are simulated there by the messages Windows sends for them.
`desktop` really shows the desktop, opens windows of its own and Quick add, and raises one
notification, then puts the windows back. It waits up to 40 minutes for the user to be idle for two, and otherwise does nothing.
`real` checks a real lock and a real second screen while the user carries out the steps it prints.
"""

import ctypes
import pathlib
import shutil
import sys
import tempfile
import time
import traceback

import driver
from driver import u, wt, KEYDOWN, SETTEXT
from ui_test import ROOT, check, results, settings, task, type_in

SESSION, POWER, HOTKEY, DISPLAY = 0x2B1, 0x218, 0x312, 0x7E
OWN_KEY = "Ctrl+Alt+Shift+F10"
WAIT_MINUTES = 40


def constant(name):
    """Reads a message number from the source, so that the two cannot drift apart."""
    for line in (ROOT / "src/platform/ipc.rs").read_text(encoding="utf8").splitlines():
        if f"const {name}:" in line:
            return driver.WM_APP + int(line.split("+")[1].strip(" ;"))
    raise KeyError(name)


def foreground():
    u.GetForegroundWindow.restype = wt.HWND
    name = ctypes.create_unicode_buffer(200)
    w = u.GetForegroundWindow()
    u.GetClassNameW(wt.HWND(w), name, 200)
    return w, name.value


def idle():
    """Seconds since the user last touched the mouse or keyboard."""
    info = (wt.DWORD * 2)(8, 0)
    u.GetLastInputInfo(info)
    return (driver.k.GetTickCount() - info[1] & 0xFFFFFFFF) / 1000


def tray_icon(app):
    class Id(ctypes.Structure):
        _fields_ = [("size", wt.DWORD), ("hwnd", wt.HWND), ("id", wt.UINT), ("guid", ctypes.c_byte * 16)]

    i, r = Id(hwnd=app.window("Monitor"), id=1), wt.RECT()
    i.size = ctypes.sizeof(i)
    return ctypes.windll.shell32.Shell_NotifyIconGetRect(ctypes.byref(i), ctypes.byref(r)) == 0


def new_app(exe, base, name, **values):
    app = driver.App(exe, base / name)
    app.cli("add", "First task")
    settings(app.folder, **{"hotkey": OWN_KEY, **values})
    return app


def post(app, msg, w=0, l=0):
    u.PostMessageW(app.window("Monitor"), msg, w, l)


def session(exe, base):
    """Focus, lock, sleep and Explorer, in always-on-top mode."""
    app = new_app(exe, base, "session", mode="on-top")
    before = foreground()[0]
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        stolen = app.pid() == driver.pid_of(foreground()[0])
        check("showing does not take the keyboard focus", not stolen, (before, foreground()))
        ex = u.GetWindowLongPtrW(wt.HWND(app.window()), -20)
        check("no taskbar button", not ex & 0x40000 and u.GetWindow(wt.HWND(app.window()), 4), hex(ex))
        app.wait(lambda: tray_icon(app), 10, "tray icon")
        check("tray icon is present", True)
        ids = app.pid(), app.pid("Monitor")
        app.start().wait(30)
        time.sleep(0.5)
        check("a second start opens nothing new", ids == (app.pid(), app.pid("Monitor")))

        post(app, SESSION, 7)
        app.wait(lambda: not app.window(), 15, "end on lock")
        check("lock ends the UI", True)
        post(app, SESSION, 8)
        app.wait(app.visible, 30, "return on unlock")
        check("unlock brings it back", True)
        post(app, POWER, 4)
        app.wait(lambda: not app.window(), 15, "end on sleep")
        check("sleep ends the UI", True)
        post(app, POWER, 18)
        app.wait(app.visible, 30, "return on resume")
        check("resume brings it back", True)

        u.SendMessageW(app.window("Monitor"), u.RegisterWindowMessageW("TaskbarCreated"), 0, 0)
        check("the tray icon survives an Explorer restart message", tray_icon(app))
        origin = app.state()["origin"]
        u.SendMessageW(app.window(), DISPLAY, 32, 0)
        check("a display change keeps the place", app.visible() and app.state()["origin"] == origin)

        app.button("Add")
        type_in(app, "مسودة لم تُحفظ")
        u.PostMessageW(app.window(), driver.EXIT, 0, 0)
        old = ids[0]
        app.wait(lambda: app.pid() not in (None, old) and app.visible(), 30, "restart")
        time.sleep(0.3)
        w = app.wait(lambda: next(iter(app.panels()), None), 10, "draft editor")
        text = ctypes.create_unicode_buffer(200)
        u.SendMessageW(wt.HWND(u.FindWindowExW(wt.HWND(w), None, "EDIT", None)), 0x0D, 200, ctypes.addressof(text))
        check("unfinished text survives the end of the UI", text.value == "مسودة لم تُحفظ", text.value)
    finally:
        app.stop()
    check("a full exit leaves no process", not any(app.pid(r) for r in ("Monitor", "Widget", "QuickAdd")))


def ending(exe, base):
    """The hidden timeout, starting quietly behind an application, and crashes."""
    app = new_app(exe, base, "ending", mode="desktop", hotkey="Ctrl+Alt+Shift+F6")
    if foreground()[1] in ("Progman", "WorkerW"):
        print("skip  the desktop is active, so there is no application to hide behind")
    else:
        app.start("--autostart")
        try:
            app.wait(lambda: app.window("Monitor"), 40, "monitor")
            time.sleep(3)
            check("sign-in start stays hidden behind an application", not app.visible())
            check("and starts no UI process", not app.window())
            post(app, driver.SHOW)
            app.wait(app.visible, 30, "show on request")
            check("Show TaskDesk works over an application", True)
            u.SendMessageW(app.window(), driver.HIDE, 0, 0)
        finally:
            app.stop()

    app = new_app(exe, base, "crash", mode="on-top", hotkey="Ctrl+Alt+Shift+F7")
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        for n in range(3):
            pid = app.wait(app.pid, 30, "UI process")
            app.wait(app.visible, 30, "UI on screen")
            driver.kill(pid)
            app.wait(lambda: app.pid() != pid, 10, "end of the killed process")
        time.sleep(4)
        check("three crashes in a minute stop the restarts", not app.window())
        check("the monitor survives them", app.pid("Monitor"))
        check("the data is intact", task(app, 1)["title"] == "First task")
    finally:
        app.stop()


def modes(exe, base):
    """Switching between always on top and manual from the settings panel."""
    app = new_app(exe, base, "modes", mode="on-top", hotkey="Ctrl+Alt+Shift+F4")
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        app.button("Settings")
        app.flyout_click("Mode(Manual)")
        app.wait(lambda: not app.window("Monitor"), 15, "end of the monitor")
        check("manual mode leaves no monitor", app.visible())
        app.flyout_click("Mode(OnTop)")
        app.wait(lambda: app.window("Monitor"), 30, "monitor")
        check("leaving manual mode starts it again", app.visible())
        settings(app.folder, mode="manual")
    finally:
        app.stop()
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        time.sleep(1)  # Within the moment of grace: another program may take the focus at any time.
        state = {"visible": app.visible(), "monitor": app.window("Monitor"), "ui": app.window()}
        check("a manual start opens the board alone", state["visible"] and not state["monitor"], state)
    finally:
        app.stop()


def pressure(exe, base):
    """Low memory, announced by events that stand in for the notifications of Windows."""
    def event(app, name, on):
        driver.k.OpenEventW.restype = wt.HANDLE
        h = wt.HANDLE(driver.k.OpenEventW(2, False, f"Local\\TaskDesk.Monitor{app.suffix}.{name}"))
        assert h.value, name
        (driver.k.SetEvent if on else driver.k.ResetEvent)(h)
        driver.k.CloseHandle(h)

    app = new_app(exe, base, "pressure", mode="on-top", hotkey="Ctrl+Alt+Shift+F3")
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        app.button("Add")
        type_in(app, "مسودة عند ضغط الذاكرة")
        t = time.time()
        event(app, "Low", True)
        time.sleep(3)
        check("short pressure only trims the visible board", app.visible())
        app.wait(lambda: not app.window(), 20, "end under pressure")
        check("lasting pressure ends the UI", 8 < time.time() - t < 20, time.time() - t)
        app.cli("add", "Added under pressure")
        time.sleep(5)
        check("it stays closed while memory is short", not app.window() and app.pid("Monitor"))
        post(app, driver.SHOW)
        app.wait(app.visible, 30, "show under pressure")
        time.sleep(35)
        check("opened by the user it stays, pressure or not", app.visible())
        event(app, "Low", False)
        event(app, "High", True)
        app.wait(app.visible, 30, "return after pressure")
        event(app, "High", False)
        check("it is there when memory is free again", True)
        event(app, "Low", True)
        app.wait(lambda: not app.window(), 20, "end under pressure")
        event(app, "Low", False)
        event(app, "High", True)
        app.wait(app.visible, 30, "return after pressure")
        event(app, "High", False)
        check("closed by pressure it returns by itself", True)
        time.sleep(0.5)
        check("the draft and the new task are there",
              app.panels() and any(r["title"] == "Added under pressure" for r in app.state()["rows"]))
    finally:
        app.stop()

    app = new_app(exe, base, "pressure2", mode="desktop", hotkey="Ctrl+Alt+Shift+F2", hidden_timeout_ms=30000)
    if foreground()[1] in ("Progman", "WorkerW"):
        print("skip  the desktop is active, so there is no application to hide behind")
        return
    source = (ROOT / "src/monitor.rs").read_text(encoding="utf8").splitlines()
    evaluate = next(int(l.split("=")[1].strip(" ;")) for l in source if l.startswith("const T_EVALUATE"))
    app.start("--autostart")
    try:
        app.wait(lambda: app.window("Monitor"), 40, "monitor")
        time.sleep(2)
        post(app, driver.SHOW)
        app.wait(app.visible, 30, "show on request")
        time.sleep(2)
        post(app, 0x113, evaluate)
        app.wait(lambda: not app.visible(), 5, "hide")
        time.sleep(1)
        check("hidden with a 30 second timeout the UI waits", app.window())
        event(app, "Low", True)
        t = time.time()
        app.wait(lambda: not app.window(), 10, "end at once")
        check("pressure overrides the timeout of a hidden UI", time.time() - t < 5, time.time() - t)
        post(app, driver.SHOW)
        app.wait(app.visible, 30, "show under pressure")
        check("a request by the user still opens it", True)
    finally:
        app.stop()


def shortcut(exe, base):
    """A shortcut another program already uses."""
    app = new_app(exe, base, "shortcut", mode="on-top", hotkey="Ctrl+Alt+Shift+F9")
    taken = u.RegisterHotKey(None, 1, 0x7, 0x78)
    app.start()
    ask = lambda: u.SendMessageW(app.window("Monitor"), constant("QUERY_HOTKEY"), 0, 0)
    try:
        app.wait(app.visible, 40, "widget on screen")
        check("a taken shortcut is noticed", taken and ask() == 0, (taken, ask()))
        settings(app.folder, hotkey="Ctrl+Alt+Shift+F8")
        u.SendMessageW(app.window("Monitor"), driver.SETTINGS_CHANGED, 0, 0)
        check("another shortcut works at once", ask() == 1)
    finally:
        u.UnregisterHotKey(None, 1)
        app.stop()


def on_screen():
    """The user's open windows from the highest to the lowest, without small helpers."""
    found, cloak = [], wt.DWORD()

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def each(w, _):
        ctypes.windll.dwmapi.DwmGetWindowAttribute(wt.HWND(w), 14, ctypes.byref(cloak), 4)
        name = ctypes.create_unicode_buffer(100)
        u.GetClassNameW(wt.HWND(w), name, 100)
        plain = not u.GetWindowLongPtrW(wt.HWND(w), -20) & 0x08000080
        if (u.IsWindowVisible(w) and not u.IsIconic(wt.HWND(w)) and not cloak.value and plain
                and u.GetWindowTextLengthW(wt.HWND(w)) and name.value not in ("Progman", "WorkerW", "Shell_TrayWnd")
                and not name.value.startswith("TaskDesk.")):
            found.append(w)
        return True

    u.EnumWindows(each, 0)
    return found


HELPER = r"""
import sys, tkinter
t = tkinter.Tk(); t.title("TaskDesk test window"); t.configure(bg="#444444")
W, H = t.winfo_screenwidth(), t.winfo_screenheight()
def do(line):
    if line == "half": t.overrideredirect(False); t.attributes("-topmost", False); t.geometry(f"{W//2}x{H//2}+{W//2-40}+60"); t.deiconify()
    if line == "full": t.attributes("-fullscreen", True); t.attributes("-topmost", True); t.deiconify()
    if line == "min": t.attributes("-topmost", False); t.attributes("-fullscreen", False); t.iconify()
    if line == "close": t.destroy(); return
    t.update()
    if line in ("half", "full"): t.lift(); t.focus_force()
import threading, queue
q = queue.Queue(); threading.Thread(target=lambda: [q.put(l.strip()) for l in sys.stdin], daemon=True).start()
def poll():
    while not q.empty(): do(q.get())
    t.after(30, poll)
t.withdraw(); poll(); t.mainloop()
"""


def apps(exe, base):
    """Windows of an application over the real desktop: half the screen, full screen, minimised
    and closed. The user's windows are minimised first and put back in their order at the end."""
    import subprocess

    if not wait_idle():
        return
    app = new_app(exe, base, "apps", mode="desktop", hotkey="Ctrl+Alt+Shift+F1", hidden_timeout_ms=4000)
    helper = None
    mine = lambda: [w for w in on_screen() if driver.pid_of(w) == helper.pid]

    def fresh():
        # Windows gives the foreground to a new program more readily than to one that had it.
        nonlocal helper
        if helper:
            helper.kill()
        helper = subprocess.Popen([sys.executable, "-c", HELPER], stdin=subprocess.PIPE, text=True)

    def tell(line):
        if idle() < 2:
            raise RuntimeError("the user came back; stopped early")
        helper.stdin.write(line + "\n")
        helper.stdin.flush()

    windows = on_screen()
    app.start("--autostart")
    try:
        app.wait(lambda: app.window("Monitor"), 40, "monitor")
        time.sleep(2)
        if foreground()[1] not in ("Progman", "WorkerW"):
            check("hidden while the user's application is in front", not app.visible())
        # Do not stop the script from here on: it could not put these windows back.
        print("      minimised for the test:", windows, flush=True)
        for w in windows:
            u.ShowWindowAsync(wt.HWND(w), 6)
        app.wait(app.visible, 30, "widget after the last window is minimised")
        check("minimising the last window shows the board", True)

        s = app.state()
        name = ctypes.create_unicode_buffer(100)
        a, b = s["panels"][1], s["panels"][0]
        for x, y in (((a[0] + a[2]) // 2, a[3] + 60), ((b[2] + a[0]) // 2, a[1] + 40)):
            u.WindowFromPoint.argtypes, u.WindowFromPoint.restype = [wt.POINT], wt.HWND
            u.GetClassNameW(wt.HWND(u.WindowFromPoint(wt.POINT(x, y))), name, 100)
            check("a click beside or below the panels reaches the desktop", name.value in ("SysListView32", "SHELLDLL_DefView", "Progman", "WorkerW"), name.value)

        fresh()
        tell("half")
        app.wait(lambda: mine() and foreground()[0] in mine(), 15, "half window in front")
        app.wait(lambda: not app.visible(), 5, "hide")
        check("a window on half the screen hides it", True)
        u.ShowWindowAsync(wt.HWND(mine()[0]), 6)
        app.wait(app.visible, 15, "show again")
        check("minimising that window shows it", True)
        fresh()
        tell("half")
        app.wait(lambda: mine() and foreground()[0] in mine(), 15, "half window in front again")
        app.wait(lambda: not app.visible(), 5, "hide")
        tell("min")
        time.sleep(1)
        w = foreground()[0]
        print("      after a program minimised itself the foreground is", foreground()[1], "minimised" if u.IsIconic(wt.HWND(w)) else "")
        app.wait(app.visible, 15, "show again")
        check("a program that minimises itself shows it", True)
        fresh()
        tell("full")
        app.wait(lambda: mine() and foreground()[0] in mine(), 15, "full screen in front")
        app.wait(lambda: not app.visible(), 5, "hide")
        check("a full-screen window hides it", True)
        app.wait(lambda: not app.window(), 12, "end after the timeout")
        check("the UI process ends behind it", True)
        time.sleep(2)
        check("and is not started again", not app.window())
        tell("close")
        app.wait(app.visible, 30, "show after closing")
        check("closing it brings the board back", True)
    except Exception:
        print((pathlib.Path(app.folder) / "test-log.txt").read_text(encoding="utf8"))
        raise
    finally:
        if helper:
            helper.kill()
        for w in reversed(windows):
            u.ShowWindowAsync(wt.HWND(w), 9)
            time.sleep(0.15)
        time.sleep(1)
        print("      put back", flush=True)
        app.stop()
    check("the user's windows are back", [w for w in windows if u.IsWindow(wt.HWND(w)) and u.IsIconic(wt.HWND(w))] == [])


GAME = r"""
import ctypes as c, time, tkinter
c.windll.user32.SetProcessDPIAware()
t = tkinter.Tk(); t.title("TaskDesk test game"); t.geometry("800x600+200+200"); t.update(); t.lift(); t.focus_force(); t.update()
hwnd = int(t.wm_frame(), 16)
class Desc(c.Structure):
    _fields_ = [(n, c.c_uint) for n in "w h num den format scan scaling count quality usage buffers".split()] + [
        ("window", c.c_void_p), ("windowed", c.c_int), ("effect", c.c_uint), ("flags", c.c_uint)]
W, H = c.windll.user32.GetSystemMetrics(0), c.windll.user32.GetSystemMetrics(1)
d = Desc(W, H, 0, 0, 28, 0, 0, 1, 0, 0x20, 2, hwnd, 1, 0, 0)
chain, device, context = c.c_void_p(), c.c_void_p(), c.c_void_p()
hr = c.windll.d3d11.D3D11CreateDeviceAndSwapChain(None, 1, None, 0, None, 0, 7, c.byref(d), c.byref(chain), c.byref(device), None, c.byref(context))
assert hr == 0, hex(hr & 0xFFFFFFFF)
def call(index, *types):
    table = c.cast(c.cast(chain, c.POINTER(c.c_void_p))[0], c.POINTER(c.c_void_p))
    return c.WINFUNCTYPE(c.c_long, c.c_void_p, *types)(table[index])
full, end = c.c_int(), time.time() + 5
while not full.value and time.time() < end:
    call(10, c.c_int, c.c_void_p)(chain, 1, None); t.update()
    call(11, c.POINTER(c.c_int), c.c_void_p)(chain, c.byref(full), None); time.sleep(0.05)
print("exclusive" if full.value else "windowed", flush=True)
end, frames = time.time() + 12, 0
while time.time() < end:
    call(8, c.c_uint, c.c_uint)(chain, 1, 0); t.update(); frames += 1
call(11, c.POINTER(c.c_int), c.c_void_p)(chain, c.byref(full), None)
print(frames, "still exclusive" if full.value else "lost", flush=True)
call(10, c.c_int, c.c_void_p)(chain, 0, None); call(2)(chain); t.destroy()
"""


def game(exe, base):
    """Direct3D in exclusive full screen, the way games use the screen, at the present resolution."""
    import subprocess

    if not wait_idle():
        return
    app = new_app(exe, base, "game", mode="desktop", hotkey="Ctrl+Alt+Shift+F1", hidden_timeout_ms=3000)
    windows, player = on_screen(), None
    app.start("--autostart")
    try:
        app.wait(lambda: app.window("Monitor"), 40, "monitor")
        # Do not stop the script from here on: it could not put these windows back.
        print("      minimised for the test:", windows, flush=True)
        for w in windows:
            u.ShowWindowAsync(wt.HWND(w), 6)
        app.wait(app.visible, 30, "widget on the desktop")
        player = subprocess.Popen([sys.executable, "-c", GAME], stdout=subprocess.PIPE, text=True)
        first = player.stdout.readline().strip()
        check("the game has the screen exclusively", first == "exclusive", first)
        app.wait(lambda: not app.visible(), 5, "hide")
        check("the board hides", True)
        app.wait(lambda: not app.window(), 8, "end after the timeout")
        check("the UI process ends during the game", player.poll() is None)
        second = player.stdout.readline().strip()
        check("the game is never interrupted", second.endswith("still exclusive"), second)
        print("      frames:", second)
        app.wait(app.visible, 30, "return after the game")
        check("the board returns after the game", True)
    except Exception:
        print((pathlib.Path(app.folder) / "test-log.txt").read_text(encoding="utf8"))
        raise
    finally:
        if player:
            player.kill()
        for w in reversed(windows):
            u.ShowWindowAsync(wt.HWND(w), 9)
            time.sleep(0.15)
        time.sleep(1)
        print("      put back", flush=True)
        app.stop()
    check("the user's windows are back", not any(u.IsIconic(wt.HWND(w)) for w in windows if u.IsWindow(wt.HWND(w))))


def real(exe, base):
    """Steps only the user can take, checked while they take them: lock and unlock the computer, and
    connect and disconnect a second screen. Waits WAIT_MINUTES for each and changes nothing itself."""
    def locked():
        h = u.OpenInputDesktop(0, False, 0x100)
        name, n = ctypes.create_unicode_buffer(64), wt.DWORD()
        if h:
            u.GetUserObjectInformationW(wt.HANDLE(h), 2, name, 128, ctypes.byref(n))
            u.CloseDesktop(wt.HANDLE(h))
        return name.value != "Default"

    u.OpenInputDesktop.restype = wt.HANDLE
    app = new_app(exe, base, "real", mode="on-top", hotkey="Ctrl+Alt+Shift+F2")
    app.start()
    try:
        app.wait(app.visible, 40, "widget on screen")
        print("      1. lock the computer (Win+L), wait ten seconds, then sign in", flush=True)
        try:
            app.wait(locked, WAIT_MINUTES * 60, "lock")
        except TimeoutError:
            print("skip  the computer was not locked")
        else:
            app.wait(lambda: not app.window(), 15, "end on lock")
            check("a real lock ends the UI", locked())
            app.wait(lambda: not locked(), 12 * 3600, "sign in")
            app.wait(app.visible, 30, "return")
            check("signing in brings the board back", True)

        screens = lambda: u.GetSystemMetrics(80)
        print("      2. connect a second screen with another scale, drag the board to it, then disconnect it", flush=True)
        try:
            app.wait(lambda: screens() > 1, WAIT_MINUTES * 60, "second screen")
        except TimeoutError:
            print("skip  no second screen was connected")
            return
        scale = app.state()["scale"]
        app.wait(lambda: time.sleep(0.5) or app.state()["scale"] != scale, WAIT_MINUTES * 60, "board on the other screen")
        check("the board takes the scale of the real second screen", True)
        app.wait(lambda: screens() == 1, WAIT_MINUTES * 60, "disconnect")
        app.wait(lambda: time.sleep(0.5) or app.state()["scale"] == scale, 15, "board on the remaining screen")
        (x, y), size = app.state()["origin"], app.state()["size"]
        check("disconnecting brings it back in full", 0 <= x and 0 <= y and x + size[0] * scale <= u.GetSystemMetrics(0) + 1, (x, y))
    finally:
        app.stop()


def links(exe, base):
    """Opens a folder with an Arabic name from its task, then closes that Explorer window."""
    if not wait_idle():
        return
    folder = base / "مجلد اختبار المهام"
    folder.mkdir()
    app = new_app(exe, base, "links", mode="on-top", hotkey="Ctrl+Alt+Shift+F12")
    app.cli("link", 1, "--path", folder)
    app.start()
    titled = lambda: u.FindWindowW("CabinetWClass", None) and next((w for w in on_screen() if title(w).startswith(folder.name)), None)

    def title(w):
        text = ctypes.create_unicode_buffer(300)
        u.GetWindowTextW(wt.HWND(w), text, 300)
        return text.value

    try:
        app.wait(app.visible, 40, "widget on screen")
        app.click(app.row(1)["link"])
        w = app.wait(titled, 30, "Explorer window")
        check("a click on the link opens the Arabic folder", True)
        u.PostMessageW(w, 0x10, 0, 0)
        app.wait(lambda: not titled(), 15, "Explorer window closes")
    finally:
        app.stop()


def wait_idle():
    # Reading counts as working, so two quiet minutes are needed.
    end = time.time() + WAIT_MINUTES * 60
    while idle() < 120 and time.time() < end:
        time.sleep(2)
    if idle() < 120:
        print("skip  the user is working; the real desktop was left alone")
    return idle() >= 120


def desktop(exe, base):
    """The real desktop. Every window is put back by the same command that hid it."""
    import subprocess

    if not wait_idle():
        return
    app = new_app(exe, base, "desktop", mode="desktop", hotkey="Ctrl+Alt+Shift+F5")
    # Not waited for: PowerShell may take seconds to end after the desktop has already changed.
    toggle = lambda: subprocess.Popen(
        ["powershell", "-NoProfile", "-Command", "(New-Object -ComObject Shell.Application).ToggleDesktop()"]
    )
    was_desktop = foreground()[1] in ("Progman", "WorkerW")
    print("      foreground before:", foreground()[1])
    app.start("--autostart")
    shown = False
    try:
        app.wait(lambda: app.window("Monitor"), 40, "monitor")
        time.sleep(2)
        if not was_desktop:
            check("hidden while an application is active", not app.visible())
            toggle()
            shown = True
        app.wait(app.visible, 30, "widget on the desktop")
        check("the desktop brings the widget", True)
        pid = app.pid()
        if shown:
            toggle()
            shown = False
            app.wait(lambda: foreground()[1] not in ("Progman", "WorkerW", ""), 30, "application in front")
            t = time.perf_counter()
            app.wait(lambda: not app.visible(), 10, "hide")
            check("an application hides it", True)
            print(f"      hidden {round((time.perf_counter() - t) * 1000)} ms after the application came to the front")
            check("the process is still there at first", app.pid() == pid)
            app.wait(lambda: not app.window(), 12, "end after the timeout")
            check("the UI process ends after the timeout", 3 < time.perf_counter() - t < 9, time.perf_counter() - t)

        app.cli("add", "TaskDesk test reminder", "--reminder", time.strftime("%Y-%m-%d %H:%M", time.localtime(time.time() + 60)))
        post(app, HOTKEY, 1)
        w = app.wait(lambda: app.window("QuickAdd"), 30, "Quick add")
        # The window exists a moment before its text field does.
        edit = app.wait(lambda: u.IsWindowVisible(w) and u.FindWindowExW(wt.HWND(w), None, "EDIT", None), 10, "text field")
        ctypes.windll.user32.SendMessageW(wt.HWND(edit), SETTEXT, 0, ctypes.c_wchar_p("مهمة سريعة"))
        u.PostMessageW(wt.HWND(edit), KEYDOWN, 0x0D, 0)
        app.wait(lambda: not app.window("QuickAdd"), 10, "Quick add closes")
        check("Quick add saves with the board closed", app.cli("search", "مهمة سريعة")["tasks"])
        app.wait(lambda: task(app, 2)["reminded_at"], 75, "reminder")
        check("a reminder fires with the board closed", True)
    finally:
        if shown:
            toggle().wait(60)
        app.stop()


def main():
    exe = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "target/release/taskdesk.exe")
    groups = {"quiet": (session, ending, modes, pressure, shortcut), "desktop": (desktop, apps, game, links), "real": (real,)}
    names = groups | {f.__name__: (f,) for g in groups.values() for f in g if f.__name__ not in groups}
    base = pathlib.Path(tempfile.mkdtemp(prefix="taskdesk-ui-"))
    shutil.copyfile(exe, base / "taskdesk.exe")
    for test in [t for n in (sys.argv[2:] or ["quiet"]) for t in names[n]]:
        print(f"-- {test.__name__}", flush=True)
        try:
            test(base / "taskdesk.exe", base)
        except Exception:
            traceback.print_exc()
            check(f"{test.__name__} finished", False)
    bad = [n for n, ok in results if not ok]
    print(f"\n{len(results) - len(bad)} passed, {len(bad)} failed")
    shutil.rmtree(base, ignore_errors=True)
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
