"""未保存关闭确认 + 空状态回归：取消 / 不保存 / 保存并关闭，截图输出到 target/uishots/。"""
import sys, os, time, ctypes, csv
sys.path.insert(0, os.path.dirname(__file__))
from drive import Driver, user32
from ctypes import wintypes

class D(Driver):
    def __init__(self, exe, args):
        import subprocess
        self.proc = subprocess.Popen([exe] + args)
        self.hwnd = None
        t0 = time.time()
        while time.time() - t0 < 15 and not self.hwnd:
            found = []
            @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
            def cb(h, l):
                p = ctypes.c_ulong(); user32.GetWindowThreadProcessId(h, ctypes.byref(p))
                if p.value == self.proc.pid and user32.IsWindowVisible(h): found.append(int(h))
                return True
            user32.EnumWindows(cb, 0)
            if found: self.hwnd = found[0]
            time.sleep(0.01)
        time.sleep(1.5)
        r = wintypes.RECT(); ctypes.windll.dwmapi.DwmGetWindowAttribute(self.hwnd, 9, ctypes.byref(r), ctypes.sizeof(r))
        self.w = r.right - r.left; self.h = r.bottom - r.top
        self.scale = user32.GetDpiForWindow(self.hwnd) / 96.0
        user32.PostMessageW(self.hwnd, 0x0006, 1, 0)
    def move(self, x, y, btn=False):
        lp = self.client_to_lparam(int(x*self.scale), int(y*self.scale))
        user32.PostMessageW(self.hwnd, 0x0200, 1 if btn else 0, lp); time.sleep(0.05)
    def down(self, x, y):
        lp = self.client_to_lparam(int(x*self.scale), int(y*self.scale))
        user32.PostMessageW(self.hwnd, 0x0201, 1, lp); time.sleep(0.05)
    def up(self, x, y):
        lp = self.client_to_lparam(int(x*self.scale), int(y*self.scale))
        user32.PostMessageW(self.hwnd, 0x0202, 0, lp); time.sleep(0.2)
    def hittest(self, x, y):
        self.move(x, y); time.sleep(0.15)
        pt = wintypes.POINT(int(x*self.scale), int(y*self.scale)); user32.ClientToScreen(self.hwnd, ctypes.byref(pt))
        user32.SendMessageW.restype = ctypes.c_ssize_t
        return user32.SendMessageW(self.hwnd, 0x84, 0, ((pt.y & 0xFFFF) << 16) | (pt.x & 0xFFFF))


root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
tmp = os.path.join(root, "target", "uitest"); os.makedirs(tmp, exist_ok=True)
out = os.path.join(root, "target", "uishots"); os.makedirs(out, exist_ok=True)
fa = os.path.join(tmp, "close_a.csv"); fb = os.path.join(tmp, "close_b.csv")
for f in (fa, fb):
    with open(f, "w", encoding="utf-8", newline="") as h: h.write("name,v\nfoo,1\nbar,2\n")
exe = os.path.join(root, "target", "release", "RustCSV.exe")
def first(f):
    with open(f, encoding="utf-8", newline="") as h: return list(csv.reader(h))[1][0]

d = D(exe, [fa, fb]); W = d.w / d.scale; H = d.h / d.scale
try:
    d.click(120, 224, double=True); d.type("X"); d.key(0x0D)       # 编辑 B 的 A1
    d.shot(os.path.join(out, "11a_dirty.png"))
    k = 1302 / 1080
    def c(x, y, **kw): d.click(x * k, y * k, **kw)
    c(260, 61); c(407, 392)                       # ✕ → 取消
    d.shot(os.path.join(out, "11c_cancel.png"))
    print("cancel: file B =", first(fb))
    c(260, 61); c(658, 392); time.sleep(1.0)      # ✕ → 保存并关闭
    print("save&close: file B =", first(fb))
    d.shot(os.path.join(out, "11d_saved_closed.png"))
    c(100, 185, double=True); d.type("Y"); d.key(0x0D)   # 编辑 A
    c(123, 61); c(579, 392); time.sleep(0.5)      # ✕ → 不保存
    print("discard: file A =", first(fa))
    d.shot(os.path.join(out, "11e_empty.png"))
finally:
    d.close()