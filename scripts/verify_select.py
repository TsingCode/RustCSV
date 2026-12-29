"""多选 / 右键菜单 / 复制粘贴 / 批量撤销 / 清空 回归。截图输出到 target/uishots/sel_*.png。
坐标基于默认窗口：表格首行中心 y=224、行高 42；行号列宽 58，本测试文件每列 110。"""
import sys, os, time, ctypes, csv
from ctypes import wintypes
sys.path.insert(0, os.path.dirname(__file__))
from drive import Driver, user32

k32 = ctypes.windll.kernel32
k32.GlobalAlloc.restype = ctypes.c_void_p; k32.GlobalLock.restype = ctypes.c_void_p
k32.GlobalLock.argtypes = [ctypes.c_void_p]; k32.GlobalUnlock.argtypes = [ctypes.c_void_p]
user32.GetClipboardData.restype = ctypes.c_void_p; user32.SetClipboardData.argtypes = [ctypes.c_uint, ctypes.c_void_p]

def clip_get():
    for _ in range(20):
        if user32.OpenClipboard(0): break
        time.sleep(0.05)
    h = user32.GetClipboardData(13)
    s = ctypes.wstring_at(k32.GlobalLock(h)) if h else ""
    if h: k32.GlobalUnlock(h)
    user32.CloseClipboard(); return s

def clip_set(s):
    data = (s + "\0").encode("utf-16-le")
    h = k32.GlobalAlloc(0x0002, len(data)); p = k32.GlobalLock(h)
    ctypes.memmove(p, data, len(data)); k32.GlobalUnlock(h)
    user32.OpenClipboard(0); user32.EmptyClipboard(); user32.SetClipboardData(13, h); user32.CloseClipboard()

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
tmp = os.path.join(root, "target", "uitest"); os.makedirs(tmp, exist_ok=True)
out = os.path.join(root, "target", "uishots"); os.makedirs(out, exist_ok=True)
f = os.path.join(tmp, "select.csv")
with open(f, "w", encoding="utf-8", newline="") as h:
    w = csv.writer(h); w.writerow(["a", "b", "c", "d"])
    for i in range(20): w.writerow([i, i * 10, f"x{i}", "y"])
def rows():
    with open(f, encoding="utf-8", newline="") as h: return list(csv.reader(h))[1:]

exe = os.path.join(root, "target", "release", "RustCSV.exe")
d = Driver(exe, f); user32.PostMessageW(d.hwnd, 0x0006, 1, 0)
def lp(x, y): return d.client_to_lparam(int(x * d.scale), int(y * d.scale))
def msg(m, x, y, wp=0): user32.PostMessageW(d.hwnd, m, wp, lp(x, y)); time.sleep(0.04)
def cx(c): return 58 + 110 * c + 55
def cy(r): return 224 + 42 * r
def drag(x0, y0, x1, y1, steps=6):
    msg(0x200, x0, y0); msg(0x201, x0, y0, 1)
    for i in range(1, steps + 1): msg(0x200, x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps, 1)
    msg(0x202, x1, y1); time.sleep(0.3)
def rclick(x, y): msg(0x200, x, y); msg(0x204, x, y, 2); msg(0x205, x, y); time.sleep(0.35)
W = d.w / d.scale; H = d.h / d.scale
def menu(x, y, i):
    """右键菜单第 i 项（前 5 项之间没有分隔线）；菜单位置算法与程序一致"""
    mx = x - 230 if x + 230 + 8 > W else x
    my = max(H - 500 - 8, 8) if y + 500 + 8 > H else y
    d.click(mx + 60, my + 6 + 36 * i + 18)
def key_ext(vk, scan):
    user32.PostMessageW(d.hwnd, 0x100, vk, (1 << 24) | (scan << 16) | 1); time.sleep(0.03)
    user32.PostMessageW(d.hwnd, 0x101, vk, (1 << 24) | (scan << 16) | (3 << 30) | 1); time.sleep(0.2)
ok = True
def check(name, cond, detail=""):
    global ok; ok &= bool(cond); print(("OK  " if cond else "FAIL") + f" {name} {detail}")
try:
    # 1) 拖动选择 A1:C3 → 右键 → 复制选区
    drag(cx(0), cy(0), cx(2), cy(2))
    d.shot(os.path.join(out, "sel_1_drag.png"))
    rclick(cx(2), cy(2)); d.shot(os.path.join(out, "sel_2_menu.png"))
    menu(cx(2), cy(2), 0); time.sleep(0.4)
    got = clip_get()
    check("拖动选区 + 右键复制", got == "0\t0\tx0\r\n1\t10\tx1\r\n2\t20\tx2", repr(got))
    # 2) 复制（含表头）
    rclick(cx(1), cy(1)); menu(cx(1), cy(1), 1); time.sleep(0.4)
    got = clip_get()
    check("复制含表头", got.startswith("a\tb\tc\r\n0\t0\tx0"), repr(got[:30]))
    # 3) 粘贴 2×2 到 B6，保存后读回；撤销一次应整体还原
    clip_set('P\tQ\r\n"多\n行"\tS')   # Excel 复制多行单元格时会加引号
    d.click(cx(1), cy(5)); rclick(cx(1), cy(5)); menu(cx(1), cy(5), 3); time.sleep(0.4)
    d.shot(os.path.join(out, "sel_3_paste.png"))
    d.click(1245, 127); time.sleep(0.8)
    r = rows()
    check("粘贴 2×2（含多行单元格）", r[5][1:3] == ["P", "Q"] and r[6][1:3] == ["多\n行", "S"], str(r[5:7]))
    d.click(903, 127); time.sleep(0.3); d.click(1245, 127); time.sleep(0.8)
    r = rows()
    check("一次撤销还原整个粘贴", r[5][1:3] == ["50", "x5"] and r[6][1:3] == ["60", "x6"], str(r[5:7]))
    # 4) 单值填充选区：选 D1:D4，粘贴 "Z"
    clip_set("Z")
    drag(cx(3), cy(0), cx(3), cy(3)); rclick(cx(3), cy(1)); menu(cx(3), cy(1), 3)
    time.sleep(0.4); d.click(1245, 127); time.sleep(0.8)
    r = rows()
    check("单值填充多格", [x[3] for x in r[:5]] == ["Z", "Z", "Z", "Z", "y"], str([x[3] for x in r[:5]]))
    # 5) Delete 清空选区 A7:B8（避开底部预览面板的拖拽边）
    drag(cx(0), cy(6), cx(1), cy(7)); key_ext(0x2E, 0x53); time.sleep(0.3)
    d.click(1245, 127); time.sleep(0.8)
    r = rows()
    check("Delete 清空选区", r[6][:2] == ["", ""] and r[7][:2] == ["", ""] and r[8][:2] == ["8", "80"] and r[0][3] == "Z", str(r[6:9]))
    # 6) 拖动选择多行区域 → 状态栏统计（拖动行号现在用于排序，见 verify_rows.py）
    drag(cx(0), cy(1), cx(3), cy(3)); time.sleep(0.5)
    d.shot(os.path.join(out, "sel_4_rows.png"))
    rclick(cx(0), cy(2)); menu(cx(0), cy(2), 0); time.sleep(0.4)
    got = clip_get()
    check("多行区域复制", got == "1\t10\tx1\tZ\r\n2\t20\tx2\tZ\r\n3\t30\tx3\tZ", repr(got))
finally:
    d.close()
print("ALL OK" if ok else "SOME FAILED")