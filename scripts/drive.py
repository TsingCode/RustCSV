import subprocess, time, ctypes, sys, os
from ctypes import wintypes
from PIL import Image
user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32
dwmapi = ctypes.windll.dwmapi
ctypes.windll.shcore.SetProcessDpiAwareness(2)

class Driver:
    def __init__(self, exe, arg=None):
        self.proc = subprocess.Popen([exe] + ([arg] if arg else []))
        self.hwnd = None
        t0 = time.time()
        while time.time() - t0 < 15:
            found = []
            @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
            def cb(h, l):
                p = ctypes.c_ulong()
                user32.GetWindowThreadProcessId(h, ctypes.byref(p))
                if p.value == self.proc.pid and user32.IsWindowVisible(h):
                    found.append(int(h))
                return True
            user32.EnumWindows(cb, 0)
            if found:
                self.hwnd = found[0]
                break
            time.sleep(0.01)
        if not self.hwnd:
            raise RuntimeError("no window")
        time.sleep(1.0)
        r = wintypes.RECT(); dwmapi.DwmGetWindowAttribute(self.hwnd, 9, ctypes.byref(r), ctypes.sizeof(r))
        self.w = r.right - r.left; self.h = r.bottom - r.top
        dpi = user32.GetDpiForWindow(self.hwnd)
        self.scale = dpi / 96.0
        print("window", self.w, self.h, "dpi scale", self.scale)
    def client_to_lparam(self, x, y):
        x = int(x); y = int(y)
        return (y << 16) | (x & 0xFFFF)
    def click(self, x, y, double=False):
        # x,y in logical client px
        cx = int(x * self.scale); cy = int(y * self.scale)
        lp = self.client_to_lparam(cx, cy)
        user32.PostMessageW(self.hwnd, 0x0200, 0, lp)
        user32.PostMessageW(self.hwnd, 0x0201, 1, lp)
        time.sleep(0.03)
        user32.PostMessageW(self.hwnd, 0x0202, 0, lp)
        time.sleep(0.05)
        if double:
            user32.PostMessageW(self.hwnd, 0x0201, 1, lp)
            time.sleep(0.03)
            user32.PostMessageW(self.hwnd, 0x0202, 0, lp)
        time.sleep(0.35)
    def key(self, vk, ch=None):
        user32.PostMessageW(self.hwnd, 0x0100, vk, 0)
        if ch:
            user32.PostMessageW(self.hwnd, 0x0102, ord(ch), 0)
        time.sleep(0.03)
        user32.PostMessageW(self.hwnd, 0x0101, vk, 0)
        time.sleep(0.15)
    def type(self, text):
        for ch in text:
            user32.PostMessageW(self.hwnd, 0x0102, ord(ch), 0)
            time.sleep(0.03)
        time.sleep(0.2)
    def shot(self, out):
        hdc = user32.GetWindowDC(self.hwnd)
        mdc = gdi32.CreateCompatibleDC(hdc)
        bmp = gdi32.CreateCompatibleBitmap(hdc, self.w, self.h)
        gdi32.SelectObject(mdc, bmp)
        user32.PrintWindow(self.hwnd, mdc, 2)
        class BMIH(ctypes.Structure):
            _fields_ = [("biSize", wintypes.DWORD), ("biWidth", wintypes.LONG), ("biHeight", wintypes.LONG), ("biPlanes", wintypes.WORD), ("biBitCount", wintypes.WORD), ("biCompression", wintypes.DWORD), ("biSizeImage", wintypes.DWORD), ("biXPelsPerMeter", wintypes.LONG), ("biYPelsPerMeter", wintypes.LONG), ("biClrUsed", wintypes.DWORD), ("biClrImportant", wintypes.DWORD)]
        bi = BMIH(); bi.biSize = ctypes.sizeof(BMIH); bi.biWidth = self.w; bi.biHeight = -self.h; bi.biPlanes = 1; bi.biBitCount = 32
        buf = ctypes.create_string_buffer(self.w * self.h * 4)
        gdi32.GetDIBits(mdc, bmp, 0, self.h, buf, ctypes.byref(bi), 0)
        Image.frombuffer("RGBA", (self.w, self.h), buf, "raw", "BGRA", 0, 1).convert("RGB").save(out)
        gdi32.DeleteObject(bmp); gdi32.DeleteDC(mdc); user32.ReleaseDC(self.hwnd, hdc)
        print("saved", out)
    def close(self):
        user32.PostMessageW(self.hwnd, 0x0010, 0, 0)
        try: self.proc.wait(timeout=3)
        except Exception: self.proc.kill()
