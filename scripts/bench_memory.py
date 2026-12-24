"""打开指定 CSV，采样进程内存（私有提交 / 工作集）并截图状态栏耗时。
用法: python scripts/bench_memory.py <exe> <csv> [秒数] [截图名] [搜索词]"""
import sys, os, time, ctypes, subprocess
from ctypes import wintypes
sys.path.insert(0, os.path.dirname(__file__))
from drive import Driver, user32

class PMC(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
                ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t), ("PrivateUsage", ctypes.c_size_t)]
k32 = ctypes.windll.kernel32; psapi = ctypes.windll.psapi
def mem(pid):
    h = k32.OpenProcess(0x0410, False, pid)
    c = PMC(); c.cb = ctypes.sizeof(c)
    psapi.GetProcessMemoryInfo(h, ctypes.byref(c), c.cb); k32.CloseHandle(h)
    return c.PrivateUsage / 2**20, c.WorkingSetSize / 2**20, c.PeakPagefileUsage / 2**20

exe, csv = sys.argv[1], sys.argv[2]
secs = float(sys.argv[3]) if len(sys.argv) > 3 else 15
d = Driver(exe, csv)
t0 = time.time(); peak_priv = 0; last = None
while time.time() - t0 < secs:
    priv, ws, peak = mem(d.proc.pid)
    peak_priv = max(peak_priv, peak); last = (priv, ws)
    time.sleep(0.25)
if len(sys.argv) > 5:
    k = (d.w / d.scale) / 1080
    d.click(130 * k, 105 * k); d.type(sys.argv[5]); time.sleep(3)
    for _ in range(8):
        priv, ws, peak = mem(d.proc.pid); peak_priv = max(peak_priv, peak); last = (priv, ws); time.sleep(0.25)
print(f"final private={last[0]:.0f}MB workingset={last[1]:.0f}MB peak_private={peak_priv:.0f}MB")
out = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "target", "uishots")
os.makedirs(out, exist_ok=True)
d.shot(os.path.join(out, sys.argv[4] if len(sys.argv) > 4 else "bench.png"))
d.close()