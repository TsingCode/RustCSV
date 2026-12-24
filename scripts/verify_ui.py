"""UI 回归脚本：标题栏命中测试、标签页溢出、预览面板编辑/拖拽、保存往返、最大化。
截图输出到 target/uishots/。坐标为 1302x831 逻辑尺寸下的默认窗口布局。"""
import sys, os, time, ctypes, csv
sys.path.insert(0, os.path.dirname(__file__))
from drive import Driver, user32
from ctypes import wintypes

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
tmp = os.path.join(root, "target", "uitest")
os.makedirs(tmp, exist_ok=True)
files = []
mp = os.path.join(tmp, "多行备注.csv")
with open(mp, "w", encoding="utf-8", newline="") as f:
    w = csv.writer(f)
    w.writerow(["备注", "编号", "状态"])
    for i in range(30):
        w.writerow([f"第{i+1}条反馈：\n玩家说登录后黑屏\n已转交客服跟进，预计明天回复", i + 1, "处理中"])
files.append(mp)
for i in range(11):
    p = os.path.join(tmp, f"S{i+1}_玩家留存与付费转化分析_明细数据.csv")
    with open(p, "w", encoding="utf-8", newline="") as f:
        f.write("a,b\n1,2\n")
    files.append(p)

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

exe = os.path.join(root, "target", "release", "RustCSV.exe")
out = os.path.join(root, "target", "uishots"); os.makedirs(out, exist_ok=True)
d = D(exe, files)
W = d.w / d.scale; H = d.h / d.scale
print("logical", W, H)
try:
    d.shot(os.path.join(out, "01_open_many.png"))
    # 命中测试：标题栏空白 / 菜单 / 最小化 / 最大化 / 关闭 / 顶边
    for name, (x, y) in {"caption": (W/2, 26), "nav_file": (165, 26), "min": (W-115, 26), "max": (W-69, 26), "close": (W-23, 26), "top_edge": (W/2, 1), "table": (W/2, 400)}.items():
        print("hit", name, d.hittest(x, y))
    # 1) 标签页下拉 → 切到「多行备注」
    d.click(W-30, 61); d.shot(os.path.join(out, "02_tabs_popup.png"))
    d.click(W-200, 80); time.sleep(0.4)
    # 2) 预览面板编辑：双击多行单元格 → 面板获得焦点，Enter 换行，点「应用」
    d.click(120, 224, double=True); time.sleep(0.4)
    d.type("【补充】"); d.key(0x0D); d.type("第二天已解决")
    d.shot(os.path.join(out, "05_panel_typing.png"))
    d.click(1127, 618)                               # 应用
    d.click(120, 259, double=True); d.type("会被Esc还原"); d.key(0x1B)   # 第 2 行：Esc 还原
    d.click(120, 294, double=True); d.type("（自动应用）")
    d.click(120, 329)                                # 点第 4 行 → 第 3 行自动应用
    d.shot(os.path.join(out, "06_after_apply.png"))
    # 3) 拖拽预览面板上边缘
    gy = 603
    d.move(600, gy); d.down(600, gy)
    for y in range(gy, 380, -20): d.move(600, y, btn=True)
    d.up(600, 380); d.shot(os.path.join(out, "07_drag_taller.png"))
    d.down(600, 380); d.up(600, 380); d.down(600, 380); d.up(600, 380)   # 双击手柄恢复默认高度
    # 4) 撤销两次
    d.click(120, 224); d.click(996, 127); d.click(996, 127)
    d.shot(os.path.join(out, "08_undo.png"))
    # 5) 长文本：滚动 / 上下键 / Home，应用并保存，读回文件校验
    d.click(120, 224, double=True); time.sleep(0.4)
    for i in range(12):
        d.key(0x0D); d.type(f"追加第{i+1}行")
    d.key(0x26); d.key(0x26); d.key(0x24); d.type(">>")
    d.shot(os.path.join(out, "09_long_scroll.png"))
    d.click(1127, 618); d.click(1245, 127); time.sleep(1.0)   # 应用、保存
    with open(mp, encoding="utf-8", newline="") as f:
        v = list(csv.reader(f))[1][0]
    ok = v.count("\n") == 14 and ">>追加第10行" in v
    print("save round-trip:", "OK" if ok else "FAIL", v.count("\n") + 1, "lines")
    # 6) 最大化
    user32.PostMessageW(d.hwnd, 0x0112, 0xF030, 0); time.sleep(0.8)
    r = wintypes.RECT(); ctypes.windll.dwmapi.DwmGetWindowAttribute(d.hwnd, 9, ctypes.byref(r), ctypes.sizeof(r))
    d.w = r.right - r.left; d.h = r.bottom - r.top
    d.shot(os.path.join(out, "10_maximized.png"))
finally:
    d.close()