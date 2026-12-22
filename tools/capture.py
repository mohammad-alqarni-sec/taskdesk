"""Takes screenshots of a private TaskDesk instance over a backdrop.

The backdrop keeps the user's own desktop out of the pictures.
"""

import tkinter
import time

from PIL import Image, ImageGrab, ImageTk

import driver


def wallpaper(size):
    """A soft gradient, enlarged from a few colours."""
    small = Image.new("RGB", (4, 3))
    small.putdata([tuple(bytes.fromhex(c)) for c in (
        "2f5d8a", "3d6f9c", "5b86a8", "86a3b5",
        "24486f", "2f5b85", "4a7496", "6f90a6",
        "17304f", "1f4266", "325a7d", "4d7390")])
    return small.resize(size, Image.Resampling.BICUBIC)


class Backdrop:
    """A topmost picture that never takes the focus."""

    def __init__(self, box):
        l, t, r, b = box
        self.box = box
        self.tk = tkinter.Tk()
        self.tk.overrideredirect(True)
        self.picture = ImageTk.PhotoImage(wallpaper((r - l, b - t)), master=self.tk)
        tkinter.Label(self.tk, image=self.picture, borderwidth=0, highlightthickness=0).pack()
        self.tk.geometry(f"{r - l}x{b - t}+{l}+{t}")
        self.tk.attributes("-topmost", True)
        self.tk.update()

    def shoot(self, app, path):
        """Raises the widget above the backdrop, then captures the rectangle."""
        self.tk.update()
        above = 0x0001 | 0x0002 | 0x0010  # keep size and position, do not activate
        u = driver.u
        u.SetWindowPos.argtypes = [driver.wt.HWND, driver.wt.HWND] + [driver.ctypes.c_int] * 4 + [driver.wt.UINT]
        mine = app.on_top()
        for w in mine:
            u.SetWindowPos(w, -1, 0, 0, 0, 0, above | 0x0200)
        time.sleep(0.25)
        self.tk.update()
        if self.covered(set(mine)):
            raise RuntimeError(f"another window is in front, {path} was not taken")
        image = ImageGrab.grab(self.box, include_layered_windows=True)
        image.save(path)
        return image

    def covered(self, mine):
        """True when a window of another program overlaps the picture: it must not be captured."""
        u, wt = driver.u, driver.wt
        frame = int(self.tk.wm_frame(), 16)
        u.GetTopWindow.restype = u.GetWindow.restype = wt.HWND
        u.GetWindow.argtypes = [wt.HWND, wt.UINT]
        w, r, cloak = u.GetTopWindow(None), wt.RECT(), wt.DWORD()
        l, t, right, b = self.box
        while w and w != frame:
            u.GetWindowRect(wt.HWND(w), driver.ctypes.byref(r))
            overlaps = r.left < right and r.right > l and r.top < b and r.bottom > t
            driver.ctypes.windll.dwmapi.DwmGetWindowAttribute(wt.HWND(w), 14, driver.ctypes.byref(cloak), 4)
            if w not in mine and overlaps and u.IsWindowVisible(w) and not cloak.value:
                return True
            w = u.GetWindow(w, 2)
        return False

    def close(self):
        self.tk.destroy()
