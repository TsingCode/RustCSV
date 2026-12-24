"""行号列与表格对齐回归：滚到顶部后继续上滚、滚到底部后继续下滚、来回快速滚动，
每一步截图并比较行号列与表格首行的位置。截图输出到 target/uishots/scroll_*.png。"""
import sys, os, time, ctypes, csv
sys.path.insert(0, os.path.dirname(__file__))
from drive import Driver, user32
from ctypes import wintypes
from PIL import Image

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
tmp = os.path.join(root, "target", "uitest"); os.makedirs(tmp, exist_ok=True)
out = os.path.join(root, "target", "uishots"); os.makedirs(out, exist_ok=True)
p = os.path.join(tmp, "scroll.csv")
with open(p, "w", encoding="utf-8", newline="") as f:
    w = csv.writer(f); w.writerow(["编号", "玩家", "消息"])
    for i in range(60):
        w.writerow([i + 1, f"玩家{i+1}", "第一行\n第二行"])
exe = sys.argv[1] if len(sys.argv) > 1 else os.path.join(root, "target", "release", "RustCSV.exe")
d = Driver(exe, p)
user32.PostMessageW(d.hwnd, 0x0006, 1, 0)

def wheel(delta, n):
    for _ in range(n):
        x, y = int(500 * d.scale), int(400 * d.scale)
        pt = wintypes.POINT(x, y); user32.ClientToScreen(d.hwnd, ctypes.byref(pt))
        lp = ((pt.y & 0xFFFF) << 16) | (pt.x & 0xFFFF)
        user32.PostMessageW(d.hwnd, 0x020A, (delta & 0xFFFF) << 16, lp)
        time.sleep(0.02)
    time.sleep(0.5)

def row_lines(img, x):
    """该列中横向分割线（行边框）的 y 坐标：颜色与上下相邻区段都不同、且很细（≤ 缩放倍数 + 1 像素）的色段。
    适配任意 DPI（150% 时线宽 1px，200% 时 2px）。"""
    px = img.load()
    y0, y1 = int(160 * d.scale), img.height - int(60 * d.scale)
    runs = []  # (起点, 长度, 亮度)
    for y in range(y0, y1):
        v = sum(px[x, y])
        if runs and abs(runs[-1][2] - v) <= 18:
            runs[-1][1] += 1
        else:
            runs.append([y, 1, v])
    thin = int(d.scale) + 1
    ys = []
    for i in range(1, len(runs) - 1):
        s0, n, v = runs[i]
        if n <= thin and abs(v - runs[i - 1][2]) > 18 and abs(v - runs[i + 1][2]) > 18 and runs[i - 1][1] > thin and runs[i + 1][1] > thin:
            ys.append(s0)
    return ys

ok = True
for name, delta, n in [("top_over", 120, 15), ("down", -120, 6), ("bottom_over", -120, 80), ("up_mid", 120, 5), ("top_again", 120, 60)]:
    wheel(delta, n)
    f = os.path.join(out, f"scroll_{name}.png"); d.shot(f)
    img = Image.open(f).convert("RGB")
    # 取不经过文字的像素列：行号列靠右侧边缘内、表格「编号」列文字右侧
    a = set(row_lines(img, int(48 * d.scale))); b = set(row_lines(img, int(135 * d.scale)))
    common = len([y for y in a if any(abs(y - z) <= 2 for z in b)])
    # 行号列的每条行分割线都必须在表格同一高度找到（表格底部另有边框 / 横向滚动条，可多出几条）
    aligned = len(a) > 3 and common >= len(a) - 1
    ok &= aligned
    print(f"{name}: rownum lines={len(a)} table lines={len(b)} matched={common} -> {'OK' if aligned else 'MISALIGNED'}")
print("ALL OK" if ok else "FAIL")
d.close()