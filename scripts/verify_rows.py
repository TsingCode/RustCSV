"""行号点击 / 行菜单（插入、删除、隐藏）/ 列插入删除 / 行拖动排序 / 另存为 / 导出筛选结果 回归。
截图输出到 target/uishots/rows_*.png。坐标基于默认窗口（逻辑像素）：表格首行中心 y=224、行高 42，
行号列宽 58，本测试文件每列 110。"""
import sys, os, time, ctypes, csv
from ctypes import wintypes
sys.path.insert(0, os.path.dirname(__file__))
from drive import Driver, user32

k32 = ctypes.windll.kernel32
k32.GlobalLock.restype = ctypes.c_void_p; k32.GlobalLock.argtypes = [ctypes.c_void_p]
k32.GlobalUnlock.argtypes = [ctypes.c_void_p]; user32.GetClipboardData.restype = ctypes.c_void_p
def clip_get():
    for _ in range(20):
        if user32.OpenClipboard(0): break
        time.sleep(0.05)
    h = user32.GetClipboardData(13)
    s = ctypes.wstring_at(k32.GlobalLock(h)) if h else ""
    if h: k32.GlobalUnlock(h)
    user32.CloseClipboard(); return s

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
tmp = os.path.join(root, "target", "uitest"); os.makedirs(tmp, exist_ok=True)
out = os.path.join(root, "target", "uishots"); os.makedirs(out, exist_ok=True)
f = os.path.join(tmp, "rows.csv")
def reset():
    with open(f, "w", encoding="utf-8", newline="") as h:
        w = csv.writer(h, lineterminator="\n"); w.writerow(["a", "b", "c", "d"])
        for i in range(12): w.writerow([i, i * 10, f"x{i}" if i % 3 else "", ""])
def read(p=f):
    with open(p, encoding="utf-8-sig", newline="") as h: return list(csv.reader(h))
reset()
exe = os.path.join(root, "target", "release", "RustCSV.exe")
d = Driver(exe, f); user32.PostMessageW(d.hwnd, 0x0006, 1, 0)
W = d.w / d.scale; H = d.h / d.scale
def lp(x, y): return d.client_to_lparam(int(x * d.scale), int(y * d.scale))
def msg(m, x, y, wp=0): user32.PostMessageW(d.hwnd, m, wp, lp(x, y)); time.sleep(0.04)
def rclick(x, y): msg(0x200, x, y); msg(0x204, x, y, 2); msg(0x205, x, y); time.sleep(0.4)
def cx(c): return 58 + 110 * c + 55
def cy(r): return 224 + 42 * r
NUM = 29
SAVE = (1245, 127); SAVE_AS = (1155, 127); UNDO = (903, 127); EXPORT = (650, 127)
def save(): d.click(*SAVE); time.sleep(0.8)
def cell_menu(x, y, i):
    mx = x - 230 if x + 230 + 8 > W else x
    my = max(H - 500 - 8, 8) if y + 500 + 8 > H else y
    d.click(mx + 60, my + 6 + 36 * i + 18)
def copy_sel(x, y):
    rclick(x, y); cell_menu(x, y, 0); time.sleep(0.4); return clip_get()
def row_menu(r):
    """右键第 r 行行号，返回菜单左上角"""
    x, y = NUM, cy(r); rclick(x, y)
    mx = x - 280 if x + 288 > W else x
    my = max(H - 368, 8) if y + 368 > H else y
    return max(mx, 8), my
ROW_ITEM = {"above": 27, "below": 67, "delete": 116, "hide": 152, "unhide": 188}
def head_menu(c):
    d.click(cx(c), 181); return cx(c) - 24, 189
HEAD_ITEM = {"insert_left": 252, "insert_right": 294, "delete": 332}
def drag(x0, y0, x1, y1, steps=8):
    msg(0x200, x0, y0); msg(0x201, x0, y0, 1)
    for i in range(1, steps + 1): msg(0x200, x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps, 1)
    time.sleep(0.2); msg(0x202, x1, y1); time.sleep(0.4)

def fill_save_dialog(path):
    """系统「另存为」对话框：填入完整路径并点保存"""
    from pywinauto import Desktop
    try:
        dlg = Desktop(backend="uia").window(process=d.proc.pid, class_name="#32770")
        dlg.wait("exists ready", timeout=10)
        dlg.child_window(auto_id="1001", control_type="Edit").set_edit_text(path); time.sleep(0.2)
        dlg.child_window(auto_id="1", control_type="Button").invoke()
        time.sleep(1.2); return True
    except Exception as e:
        print("dialog error:", repr(e)); return False

def dialog_flow(btn, path):
    d.click(*btn); time.sleep(1.5); d.click(*btn)
    ok_ = fill_save_dialog(path)
    time.sleep(0.8)
    from pywinauto import Desktop
    try:   # 取消另一个排队的对话框
        dlg = Desktop(backend="uia").window(process=d.proc.pid, class_name="#32770")
        dlg.wait("exists", timeout=3); dlg.child_window(auto_id="2", control_type="Button").invoke(); time.sleep(0.5)
    except Exception:
        pass
    return ok_

ok = True
def check(name, cond, detail=""):
    global ok; ok &= bool(cond); print(("OK  " if cond else "FAIL") + f" {name} {detail}")
try:
    # 1) 点击行号：整行选中（不管有没有数据）
    d.click(NUM, cy(0)); got = copy_sel(cx(0), cy(0))
    check("点击行号 1 选中整行", got == "0\t0\t\t", repr(got))
    d.click(NUM, cy(1)); got = copy_sel(cx(0), cy(1))
    check("点击行号 2 选中整行", got == "1\t10\tx1\t", repr(got))
    d.shot(os.path.join(out, "rows_1_click.png"))

    # 2) 行菜单：数量框输入 2 + Enter → 在第 3 行上方插入 2 行
    mx, my = row_menu(2)
    d.shot(os.path.join(out, "rows_2_menu.png"))
    d.click(mx + 280 - 60, my + ROW_ITEM["above"])   # 点数量框（不应触发插入，菜单保持打开）
    d.shot(os.path.join(out, "rows_2b_count_focus.png"))
    d.key(0x08); d.type("2"); d.key(0x0D, "\r"); time.sleep(0.4)
    d.shot(os.path.join(out, "rows_3_inserted.png"))
    save(); r = read()
    check("上方插入 2 行", [x[0] for x in r[1:6]] == ["0", "1", "", "", "2"] and len(r) == 15, str([x[0] for x in r[:7]]))

    # 3) 点击菜单项文字：在第 1 行下方插入 1 行
    mx, my = row_menu(0); d.click(mx + 40, my + ROW_ITEM["below"]); time.sleep(0.3)
    save(); r = read()
    check("下方插入 1 行", [x[0] for x in r[1:4]] == ["0", "", "1"] and len(r) == 16, str([x[0] for x in r[:5]]))

    # 4) 删除行：拖选第 2~4 行（空行、1、空行）后在行号右键删除
    drag(cx(0), cy(1), cx(0), cy(3))
    mx, my = row_menu(2); d.shot(os.path.join(out, "rows_4_multi_menu.png"))
    d.click(mx + 40, my + ROW_ITEM["delete"]); time.sleep(0.3)
    save(); r = read()
    check("删除选中的多行", [x[0] for x in r[1:4]] == ["0", "", "2"] and len(r) == 13, str([x[0] for x in r[:5]]))

    # 5) 隐藏行：只影响显示，不写入文件
    mx, my = row_menu(1); d.click(mx + 40, my + ROW_ITEM["hide"]); time.sleep(0.3)
    d.click(NUM, cy(1)); got = copy_sel(cx(0), cy(1))
    check("隐藏后第 2 行变为原第 3 行", got == "2\t20\tx2\t", repr(got))
    save(); check("隐藏行不会从文件删除", len(read()) == 13)
    mx, my = row_menu(0); d.shot(os.path.join(out, "rows_5_unhide_menu.png"))
    d.click(mx + 40, my + ROW_ITEM["unhide"]); time.sleep(0.4)
    d.click(NUM, cy(1)); got = copy_sel(cx(0), cy(1))
    check("显示隐藏行", got == "\t\t\t", repr(got))

    # 6) 列：在 a 左侧插入、删除 c
    mx, my = head_menu(0); d.shot(os.path.join(out, "rows_6_head_menu.png"))
    d.click(mx + 60, my + HEAD_ITEM["insert_left"]); time.sleep(0.3)
    save(); r = read()
    check("左侧插入列", r[0] == ["新列 1", "a", "b", "c", "d"] and r[1] == ["", "0", "0", "", ""], str(r[:2]))
    mx, my = head_menu(3); d.click(mx + 60, my + HEAD_ITEM["delete"]); time.sleep(0.3)
    save(); r = read()
    check("删除列 c", r[0] == ["新列 1", "a", "b", "d"] and r[3] == ["", "2", "20", ""], str(r[:4]))

    # 7) 按住行号拖动排序：第 1 行拖到第 4 行之后
    drag(NUM, cy(0), NUM, 203 + 42 * 4)
    d.shot(os.path.join(out, "rows_7_dragged.png"))
    d.click(NUM, cy(3)); got = copy_sel(cx(1), cy(3))
    check("拖动排序（界面）", got.startswith("\t0\t0"), repr(got))
    d.click(*UNDO); time.sleep(0.3)
    d.click(NUM, cy(0)); got = copy_sel(cx(1), cy(0))
    check("撤销拖动排序", got.startswith("\t0\t0"), repr(got))
    drag(NUM, cy(0), NUM, 203 + 42 * 4)
    save(); r = read()
    check("拖动排序后保存", [x[1] for x in r[1:6]] == ["", "2", "3", "0", "4"], str([x[1] for x in r[1:7]]))

    # 8) 另存为 / 导出筛选结果
    # 无活动桌面的自动化环境里，进程内第一次请求的原生对话框不会弹出（「打开文件」也一样，真实使用不受影响），
    # 所以每个对话框按钮点两次：填写弹出的那个，再取消另一个。每项用独立进程，避免对话框串台。
    d.proc.kill(); time.sleep(0.5)
    d = Driver(exe, f); user32.PostMessageW(d.hwnd, 0x0006, 1, 0)
    d.click(150, 127); d.type("11"); time.sleep(0.6)
    d.shot(os.path.join(out, "rows_8_filtered.png"))
    exp = os.path.join(tmp, "exported.csv")
    if os.path.exists(exp): os.remove(exp)
    check("导出对话框", dialog_flow(EXPORT, exp))
    r = read(exp) if os.path.exists(exp) else []
    check("导出筛选结果", r == [["新列 1", "a", "b", "d"], ["", "11", "110", ""]], str(r))

    d.proc.kill(); time.sleep(0.5)
    d = Driver(exe, f); user32.PostMessageW(d.hwnd, 0x0006, 1, 0)
    d.click(cx(1) + 40, cy(1), double=True); d.type("Z"); d.key(0x0D, "\r"); time.sleep(0.3)
    before = open(f, encoding="utf-8").read()
    sa = os.path.join(tmp, "rows_copy.csv")
    if os.path.exists(sa): os.remove(sa)
    check("另存为对话框", dialog_flow(SAVE_AS, sa))
    check("另存为不改原文件", open(f, encoding="utf-8").read() == before)
    r = read(sa) if os.path.exists(sa) else []
    check("另存为写入新文件（含修改）", len(r) == 13 and r[2][1] == "Z2", str([x[1] for x in r[:4]]))
    d.shot(os.path.join(out, "rows_9_saved_as.png"))
    # 9) 滚动到中间后点击 / 拖动行号（之前坐标换算符号写反，只在顶部能用）
    sf = os.path.join(tmp, "scroll.csv")
    with open(sf, "w", encoding="utf-8", newline="") as h:
        w = csv.writer(h, lineterminator="\n"); w.writerow(["n", "v"])
        for i in range(300): w.writerow([i, f"v{i}"])
    d.proc.kill(); time.sleep(0.5)
    d = Driver(exe, sf); user32.PostMessageW(d.hwnd, 0x0006, 1, 0)
    pt = wintypes.POINT(int(cx(0) * d.scale), int(cy(3) * d.scale)); user32.ClientToScreen(d.hwnd, ctypes.byref(pt))
    for _ in range(6):
        user32.PostMessageW(d.hwnd, 0x020A, (-120 & 0xFFFF) << 16, (pt.y << 16) | (pt.x & 0xFFFF)); time.sleep(0.08)
    time.sleep(0.4)
    d.click(NUM, cy(0)); got = copy_sel(cx(0), cy(0))
    top = int(got.split("\t")[0]) if got and got.split("\t")[0].isdigit() else -1
    check("滚动后点击行号选中整行", top > 5 and got == f"{top}\tv{top}", repr(got))
    d.shot(os.path.join(out, "rows_10_scrolled_click.png"))
    drag(NUM, cy(0), NUM, 203 + 42 * 4)
    d.click(NUM, cy(3)); got = copy_sel(cx(0), cy(3))
    check("滚动后拖动排序", got == f"{top}\tv{top}", repr(got))
    save(); r = read(sf)
    check("滚动后拖动排序保存", r[top + 4][0] == str(top) and r[top + 1][0] == str(top + 1), str([x[0] for x in r[top:top + 6]]))

    # 10) 表头左右拖动排序 + 插入 N 列
    cf = os.path.join(tmp, "cols.csv")
    with open(cf, "w", encoding="utf-8", newline="") as h:
        w = csv.writer(h, lineterminator="\n"); w.writerow(["a", "b", "c", "d"])
        for i in range(8): w.writerow([f"a{i}", f"b{i}", f"c{i}", f"d{i}"])
    d.proc.kill(); time.sleep(0.5)
    d = Driver(exe, cf); user32.PostMessageW(d.hwnd, 0x0006, 1, 0)
    drag(cx(0), 181, cx(2) + 30, 181)
    d.shot(os.path.join(out, "rows_11_col_drag.png"))
    drag(cx(3), 181, cx(0) - 40, 181)
    d.click(*UNDO); time.sleep(0.3); d.click(*UNDO); time.sleep(0.3)
    save(); r = read(cf)
    check("撤销两次表头拖动", r[0] == ["a", "b", "c", "d"], str(r[0]))
    d.click(940, 127); time.sleep(0.3)   # 重做按钮
    save(); r = read(cf)
    check("表头拖动排序（重做后保存）", r[0] == ["b", "c", "a", "d"] and r[1] == ["b0", "c0", "a0", "d0"], str(r[:2]))
    drag(cx(3), 181, cx(0) - 40, 181)
    save(); r = read(cf)
    check("表头拖到最左", r[0] == ["d", "b", "c", "a"], str(r[0]))
    mx, my = head_menu(3); d.shot(os.path.join(out, "rows_12_head_count.png"))
    d.click(mx + 218, my + HEAD_ITEM["insert_right"])     # 点数量框
    d.key(0x08); d.type("3"); d.key(0x0D, "\r"); time.sleep(0.4)
    save(); r = read(cf)
    check("右侧插入 3 列", r[0] == ["d", "b", "c", "a", "新列 1", "新列 2", "新列 3"] and r[1] == ["d0", "b0", "c0", "a0", "", "", ""], str(r[:2]))
    mx, my = head_menu(0); d.click(mx + 60, my + HEAD_ITEM["insert_left"]); time.sleep(0.3)
    save(); r = read(cf)
    check("左侧插入 1 列（保存后列名不重复）", r[0][:2] == ["新列 4", "d"] and len(r[0]) == 8, str(r[0]))
    # 11) 搜索过滤状态下拖动行号 + 排序状态下拒绝拖动
    ff = os.path.join(tmp, "filt.csv")
    with open(ff, "w", encoding="utf-8", newline="") as h:
        w = csv.writer(h, lineterminator="\n"); w.writerow(["n"])
        for i in range(30): w.writerow([f"r{i}"])
    d.proc.kill(); time.sleep(0.5)
    d = Driver(exe, ff); user32.PostMessageW(d.hwnd, 0x0006, 1, 0)
    d.click(150, 127); d.type("r1"); time.sleep(0.8)          # 可见：r1, r10..r19
    drag(NUM, cy(0), NUM, 203 + 42 * 3)                        # r1 拖到 r12 之前
    d.shot(os.path.join(out, "rows_13_filtered_drag.png"))
    d.click(NUM, cy(2)); got = copy_sel(cx(0), cy(2))
    check("搜索状态下拖动（界面）", got == "r1", repr(got))
    d.click(150, 127)
    for _ in range(2): d.key(0x08)
    time.sleep(0.6); save(); r = read(ff)
    check("搜索状态下拖动（文件）", [x[0] for x in r[10:14]] == ["r10", "r11", "r1", "r12"] and r[2][0] == "r2", str([x[0] for x in r[1:15]]))
    mx, my = head_menu(0); d.click(mx + 60, my + 18); time.sleep(0.6)     # 升序排列
    before = open(ff, encoding="utf-8").read()
    drag(NUM, cy(0), NUM, 203 + 42 * 3); save()
    check("排序状态下拒绝拖动", open(ff, encoding="utf-8").read() == before)
    d.shot(os.path.join(out, "rows_14_sorted_block.png"))
finally:
    d.proc.kill()
print("ALL OK" if ok else "SOME FAILED")