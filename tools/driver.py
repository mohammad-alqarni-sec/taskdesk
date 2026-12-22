"""Drives a private TaskDesk instance through window messages, for tests and screenshots.

It never moves the user's mouse and uses its own data folder, so the installed TaskDesk and its
tasks are not involved. Needs Python 3 on the developer's machine only. Coordinates are pixels.
"""

import ctypes
import json
import os
import subprocess
import time
from ctypes import wintypes as wt

u = ctypes.WinDLL("user32", use_last_error=True)
k = ctypes.WinDLL("kernel32", use_last_error=True)
psapi = ctypes.WinDLL("psapi", use_last_error=True)
u.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
u.FindWindowW.restype = wt.HWND
u.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u.SendMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u.IsWindowVisible.argtypes = [wt.HWND]
u.FindWindowExW.restype = u.GetWindow.restype = wt.HWND
u.GetWindowLongPtrW.argtypes = [wt.HWND, ctypes.c_int]
u.GetWindowLongPtrW.restype = ctypes.c_ssize_t
u.GetWindowThreadProcessId.argtypes = [wt.HWND, ctypes.POINTER(wt.DWORD)]

WM_APP = 0x8000
DATA_CHANGED, SETTINGS_CHANGED, SHOW, HIDE, EXIT = (WM_APP + i for i in range(1, 6))
DUMP = WM_APP + 62
MOVE, DOWN, UP, DOUBLE, RUP = 0x200, 0x201, 0x202, 0x203, 0x205
KEYDOWN, WM_CHAR, SETTEXT = 0x100, 0x102, 0x0C


def suffix(folder):
    h = 0xCBF29CE484222325
    for b in folder.lower().replace("/", "\\").rstrip("\\").encode("utf8"):
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f".{h:016x}"


def lparam(x, y):
    return ((y & 0xFFFF) << 16) | (x & 0xFFFF)


class App:
    def __init__(self, exe, folder):
        self.exe, self.folder = str(exe), str(folder)
        self.env = dict(os.environ, TASKDESK_DATA_DIR=self.folder, TASKDESK_TEST="1")
        self.suffix = suffix(self.folder)

    def cli(self, *args, check=True):
        r = subprocess.run([self.exe, *map(str, args), "--json"], env=self.env, capture_output=True)
        if check and r.returncode:
            raise RuntimeError(f"exit code {r.returncode}: " + (r.stdout + r.stderr).decode("utf8", "replace"))
        return json.loads(r.stdout.decode("utf8"))

    def start(self, *args):
        return subprocess.Popen([self.exe, *args], env=self.env, creationflags=8)  # detached

    def window(self, role="Widget"):
        return u.FindWindowW(f"TaskDesk.{role}{self.suffix}", None)

    def panels(self):
        """The open flyout and title editor."""
        names = (f"TaskDesk.Widget{self.suffix}.{n}" for n in ("Editor", "Flyout"))
        return [w for w in (u.FindWindowW(n, None) for n in names) if w and u.IsWindowVisible(w)]

    def on_top(self):
        """This instance's visible windows from the lowest to the highest."""
        mine, found = self.pid(), []

        @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
        def each(w, _):
            p = wt.DWORD()
            u.GetWindowThreadProcessId(w, ctypes.byref(p))
            if p.value == mine and u.IsWindowVisible(w):
                found.append(w)
            return True

        u.EnumWindows(each, 0)
        return found[::-1]

    def wait(self, test, seconds=10, what="condition"):
        end = time.perf_counter() + seconds
        while time.perf_counter() < end:
            value = test()
            if value:
                return value
            time.sleep(0.01)
        raise TimeoutError(what)

    def visible(self):
        w = self.window()
        return bool(w and u.IsWindowVisible(w))

    def state(self):
        path = os.path.join(self.folder, "ui-state.json")
        if os.path.exists(path):
            os.remove(path)
        w = self.wait(self.window, what="widget window")
        # Nothing is written while a message box is closing or a command is still running.
        self.wait(lambda: u.SendMessageW(w, DUMP, 0, 0) or os.path.exists(path), 5, "state")
        with open(path, encoding="utf8") as f:
            return json.load(f)

    def at(self, screen, hwnd=None, origin=None):
        origin = origin or self.state()["origin"]
        return screen[0] - origin[0], screen[1] - origin[1]

    def send(self, msg, screen, wparam=0):
        x, y = self.at(screen)
        u.SendMessageW(self.window(), msg, wparam, lparam(x, y))

    def click(self, screen):
        for m in (MOVE, DOWN, UP):
            self.send(m, screen)

    def button(self, name):
        l, t, r, b = self.state()["buttons"][name]
        self.click(((l + r) // 2, (t + b) // 2))

    def row(self, task):
        return next(r for r in self.state()["rows"] if r["id"] == task)

    def center(self, task):
        l, t, r, b = self.row(task)["rect"]
        return (l + r) // 2, (t + b) // 2

    def drag(self, start, end, drop=True, steps=6):
        w, r = self.window(), wt.RECT()

        def send(m, x, y):
            # The window itself moves while the group is dragged.
            u.GetWindowRect(wt.HWND(w), ctypes.byref(r))
            u.SendMessageW(w, m, 1, lparam(x - r.left, y - r.top))

        send(MOVE, *start)
        send(DOWN, *start)
        for i in range(1, steps + 1):
            send(MOVE, start[0] + (end[0] - start[0]) * i // steps, start[1] + (end[1] - start[1]) * i // steps)
        if drop:
            send(UP, *end)

    def flyout_click(self, act):
        f = self.state()["flyout"]
        l, t, r, b = next(h["rect"] for h in f["hits"] if h["act"].startswith(act))
        p = lparam((l + r) // 2, (t + b) // 2)
        for m in (MOVE, DOWN, UP):
            u.SendMessageW(f["hwnd"], m, 0, p)

    def field(self, name, text=None):
        f = self.state()["flyout"]
        field = next(x for x in f["fields"] if x["field"] == name)
        if text is not None:
            ctypes.windll.user32.SendMessageW(wt.HWND(field["hwnd"]), SETTEXT, 0, ctypes.c_wchar_p(text))
        return field

    def pid(self, role="Widget"):
        w, p = self.window(role), wt.DWORD()
        if not w:
            return None
        u.GetWindowThreadProcessId(w, ctypes.byref(p))
        return p.value

    def stop(self):
        for role in ("Monitor", "Widget", "QuickAdd"):
            w = self.window(role)
            if w:
                u.PostMessageW(w, EXIT if role != "QuickAdd" else 0x10, 0, 0)
        t = time.perf_counter()
        self.wait(lambda: not any(self.window(r) for r in ("Monitor", "Widget", "QuickAdd")), 30, "exit")
        if time.perf_counter() - t > 5:
            print(f"      slow exit: {time.perf_counter() - t:.1f} s")


def pid_of(window):
    p = wt.DWORD()
    u.GetWindowThreadProcessId(wt.HWND(window), ctypes.byref(p))
    return p.value


def kill(pid):
    """Ends one test process the hard way, as a crash would."""
    k.OpenProcess.restype = wt.HANDLE
    h = wt.HANDLE(k.OpenProcess(1, False, pid))
    k.TerminateProcess(h, 1)
    k.CloseHandle(h)


def open_process(pid):
    k.OpenProcess.restype = wt.HANDLE
    return wt.HANDLE(k.OpenProcess(0x1000, False, pid))


def exit_code(handle):
    """The exit code of a process, "running" while it lives."""
    code = wt.DWORD()
    k.GetExitCodeProcess(handle, ctypes.byref(code))
    return "running" if code.value == 259 else hex(code.value)


class Memory(ctypes.Structure):
    _fields_ = [("cb", wt.DWORD), ("faults", wt.DWORD)] + [
        (n, ctypes.c_size_t)
        for n in ("peak_ws", "ws", "qpp", "qp", "qpnp", "qnp", "pagefile", "peak_pagefile", "private", "private_ws", "shared")
    ]


def measure(pid):
    """Private working set, private bytes, CPU seconds, handles, GDI and USER objects."""
    k.OpenProcess.restype = wt.HANDLE
    h = wt.HANDLE(k.OpenProcess(0x1000 | 0x10, False, pid) or 0)
    if not h:
        return None
    m = Memory()
    m.cb = ctypes.sizeof(m)
    ok = psapi.GetProcessMemoryInfo(h, ctypes.byref(m), m.cb)
    times = [wt.FILETIME() for _ in range(4)]
    k.GetProcessTimes(h, *map(ctypes.byref, times))
    cpu = sum((t.dwHighDateTime << 32 | t.dwLowDateTime) / 1e7 for t in times[2:])
    n = wt.DWORD()
    k.GetProcessHandleCount(h, ctypes.byref(n))
    gdi, user = u.GetGuiResources(h, 0), u.GetGuiResources(h, 1)
    k.CloseHandle(h)
    mib = lambda v: round(v / 1048576, 2)
    return {
        "private_ws_mib": mib(m.private_ws) if ok else None, "private_mib": mib(m.private), "ws_mib": mib(m.ws),
        "cpu_s": round(cpu, 3), "handles": n.value, "gdi": gdi, "user": user,
    }
