import subprocess, time, ctypes, sys, os
from ctypes import wintypes
from PIL import Image
user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32
dwmapi = ctypes.windll.dwmapi

exe = sys.argv[1]
out = sys.argv[2]
arg = sys.argv[3] if len(sys.argv) > 3 else None
wait = float(sys.argv[4]) if len(sys.argv) > 4 else 1.5
ctypes.windll.shcore.SetProcessDpiAwareness(2)

proc = subprocess.Popen([exe] + ([arg] if arg else []))
hwnd = None
t0 = time.time()
while time.time() - t0 < 15:
    found = []
    @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    def cb(h, l):
        p = ctypes.c_ulong()
        user32.GetWindowThreadProcessId(h, ctypes.byref(p))
        if p.value == proc.pid and user32.IsWindowVisible(h):
            found.append(int(h))
        return True
    user32.EnumWindows(cb, 0)
    if found:
        hwnd = found[0]
        break
    time.sleep(0.01)
if not hwnd:
    print("no window"); proc.kill(); sys.exit(1)
time.sleep(wait)
rect = wintypes.RECT()
dwmapi.DwmGetWindowAttribute(hwnd, 9, ctypes.byref(rect), ctypes.sizeof(rect))
w = rect.right - rect.left; h = rect.bottom - rect.top
hdc = user32.GetWindowDC(hwnd)
mdc = gdi32.CreateCompatibleDC(hdc)
bmp = gdi32.CreateCompatibleBitmap(hdc, w, h)
gdi32.SelectObject(mdc, bmp)
user32.PrintWindow(hwnd, mdc, 2)
class BMIH(ctypes.Structure):
    _fields_ = [("biSize", wintypes.DWORD), ("biWidth", wintypes.LONG), ("biHeight", wintypes.LONG), ("biPlanes", wintypes.WORD), ("biBitCount", wintypes.WORD), ("biCompression", wintypes.DWORD), ("biSizeImage", wintypes.DWORD), ("biXPelsPerMeter", wintypes.LONG), ("biYPelsPerMeter", wintypes.LONG), ("biClrUsed", wintypes.DWORD), ("biClrImportant", wintypes.DWORD)]
bi = BMIH(); bi.biSize = ctypes.sizeof(BMIH); bi.biWidth = w; bi.biHeight = -h; bi.biPlanes = 1; bi.biBitCount = 32
buf = ctypes.create_string_buffer(w * h * 4)
gdi32.GetDIBits(mdc, bmp, 0, h, buf, ctypes.byref(bi), 0)
img = Image.frombuffer("RGBA", (w, h), buf, "raw", "BGRA", 0, 1).convert("RGB")
img.save(out)
print("saved", out, w, h)
gdi32.DeleteObject(bmp); gdi32.DeleteDC(mdc); user32.ReleaseDC(hwnd, hdc)
if len(sys.argv) > 5 and sys.argv[5] == "keep":
    print("HWND", hwnd, "PID", proc.pid)
else:
    user32.PostMessageW(hwnd, 0x0010, 0, 0)
    try: proc.wait(timeout=3)
    except Exception: proc.kill()
