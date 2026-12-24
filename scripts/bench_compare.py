"""对比不同软件打开同一个 CSV 的耗时与内存（Windows）。
用法：python scripts/bench_compare.py <应用名> <CSV 路径> [超时秒数]
应用名：rustcsv | excel | vscode | notepad | sublime
测量方式：
  - 启动前先把文件完整读一遍，保证所有软件都在「热缓存」条件下比较（排除磁盘差异）
  - 每 200ms 采样一次该软件的整个进程树：私有内存（任务管理器「提交大小」）、CPU 时间、窗口是否「未响应」
  - 「打开耗时」= 启动到 CPU 持续空闲（连续 3 秒总 CPU < 0.3 核·秒）之前最后一次忙碌的时刻
  - 软件空闲且有弹窗在等待时（如 Excel「文件未完全加载」），截图该弹窗并自动确认（是 / 确定），继续计时到真正显示数据
  - 结束时截图到 target/bench/shots/ 供人工核对（是否真的显示了数据 / 是否弹出了截断、拒绝打开的提示）
  - 结束时先正常关闭（避免 Excel 记录“上次打开时出现严重错误”），关不掉再强制结束
结果以 JSON 追加到 target/bench/results.jsonl"""
import sys, os, time, json, ctypes, subprocess, tempfile
from ctypes import wintypes
import psutil
sys.path.insert(0, os.path.dirname(__file__))
from PIL import Image

user32 = ctypes.windll.user32; gdi32 = ctypes.windll.gdi32; dwm = ctypes.windll.dwmapi
ctypes.windll.shcore.SetProcessDpiAwareness(2)
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
out_dir = os.path.join(root, "target", "bench"); shots = os.path.join(out_dir, "shots")
os.makedirs(shots, exist_ok=True)

app, csv_path = sys.argv[1], os.path.abspath(sys.argv[2])
# vscode-force：VS Code 拒绝显示大文件时自动点「Open Anyway」，测强制打开的代价
force = app.endswith("-force")
app = app.replace("-force", "")
timeout = float(sys.argv[3]) if len(sys.argv) > 3 else 180

# 宿主环境若带有 ELECTRON_RUN_AS_NODE（例如在 Electron 应用的终端里运行），VS Code 会被当成 Node 启动
ENV = {k: v for k, v in os.environ.items() if k.upper() != "ELECTRON_RUN_AS_NODE"}

def launch():
    if app == "rustcsv":
        return subprocess.Popen([os.path.join(root, "target", "release", "RustCSV.exe"), csv_path], env=ENV)
    if app == "excel":
        # /x：独立的新 Excel 进程，不影响已打开的 Excel
        return subprocess.Popen([r"C:\Program Files\Microsoft Office\root\Office16\EXCEL.EXE", "/x", csv_path], env=ENV)
    if app == "vscode":
        ud = tempfile.mkdtemp(prefix="vsc-bench-"); ed = tempfile.mkdtemp(prefix="vsc-ext-")
        return subprocess.Popen([r"C:\Program Files\Microsoft VS Code\Code.exe", "--user-data-dir", ud, "--extensions-dir", ed,
                                 "--disable-extensions", "--new-window", "--skip-welcome", "--skip-release-notes", csv_path], env=ENV)
    if app == "sublime":
        return subprocess.Popen([r"C:\Program Files\Sublime Text 3\sublime_text.exe", csv_path], env=ENV)
    if app == "notepad":
        return subprocess.Popen(["notepad.exe", csv_path], env=ENV)
    raise SystemExit("unknown app")

# 启动器会把工作交给新进程（随后自己退出）的应用：按进程名 + 启动时间找出本次启动的进程
NAMES = {"notepad": "notepad.exe", "sublime": "sublime_text.exe", "vscode": "code.exe"}

def tree(proc):
    ps = []
    try:
        ps = [proc] + proc.children(recursive=True)
    except psutil.Error:
        pass
    if app in NAMES:  # 单实例应用：启动器可能把文件交给新起的主进程
        ps += [p for p in psutil.process_iter(["name", "create_time"]) if (p.info["name"] or "").lower() == NAMES[app] and p.info["create_time"] >= t_launch - 1]
    uniq = {}
    for p in ps:
        uniq[p.pid] = p
    return list(uniq.values())

def windows(pids):
    found = []
    @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    def cb(h, l):
        pid = ctypes.c_ulong(); user32.GetWindowThreadProcessId(h, ctypes.byref(pid))
        if pid.value in pids and user32.IsWindowVisible(h):
            r = wintypes.RECT(); user32.GetWindowRect(h, ctypes.byref(r))
            area = (r.right - r.left) * (r.bottom - r.top)
            if area > 200 * 150:
                found.append((area, int(h)))
        return True
    user32.EnumWindows(cb, 0)
    return [h for _, h in sorted(found, reverse=True)]

def shot(h, path):
    r = wintypes.RECT(); dwm.DwmGetWindowAttribute(h, 9, ctypes.byref(r), ctypes.sizeof(r))
    w, hh = r.right - r.left, r.bottom - r.top
    if w <= 0 or hh <= 0: return
    hdc = user32.GetWindowDC(h); mdc = gdi32.CreateCompatibleDC(hdc)
    bmp = gdi32.CreateCompatibleBitmap(hdc, w, hh); gdi32.SelectObject(mdc, bmp)
    user32.PrintWindow(h, mdc, 2)
    class BMIH(ctypes.Structure):
        _fields_ = [("biSize", wintypes.DWORD), ("biWidth", wintypes.LONG), ("biHeight", wintypes.LONG), ("biPlanes", wintypes.WORD), ("biBitCount", wintypes.WORD), ("biCompression", wintypes.DWORD), ("biSizeImage", wintypes.DWORD), ("biXPelsPerMeter", wintypes.LONG), ("biYPelsPerMeter", wintypes.LONG), ("biClrUsed", wintypes.DWORD), ("biClrImportant", wintypes.DWORD)]
    bi = BMIH(); bi.biSize = ctypes.sizeof(BMIH); bi.biWidth = w; bi.biHeight = -hh; bi.biPlanes = 1; bi.biBitCount = 32
    buf = ctypes.create_string_buffer(w * hh * 4)
    gdi32.GetDIBits(mdc, bmp, 0, hh, buf, ctypes.byref(bi), 0)
    Image.frombuffer("RGBA", (w, hh), buf, "raw", "BGRA", 0, 1).convert("RGB").save(path)
    gdi32.DeleteObject(bmp); gdi32.DeleteDC(mdc); user32.ReleaseDC(h, hdc)

# 热缓存
with open(csv_path, "rb") as f:
    while f.read(64 << 20):
        pass

t_launch = time.time()
proc = psutil.Process(launch().pid)
peak = 0.0; last_busy = None; t_window = None; hung = 0.0; samples = []
dialogs = []; handled = set(); last_alive = 0.0
def title_of(h):
    buf = ctypes.create_unicode_buffer(256); user32.GetWindowTextW(h, buf, 256); return buf.value
def answer(h):
    """用 UI 自动化按下弹窗里的「是 / 确定 / 打开」按钮，返回弹窗正文与按下的按钮"""
    from pywinauto import Desktop
    text, pressed = "", ""
    try:
        w = Desktop(backend="uia").window(handle=h)
        texts = [c.window_text() for c in w.descendants() if c.element_info.control_type in ("Text", "Document") and c.window_text()]
        text = " ".join(texts)[:300]
        buttons = [b for b in w.descendants(control_type="Button") if b.window_text()]
        for want in ("是", "确定", "打开", "Yes", "OK", "Open"):
            for b in buttons:
                if b.window_text().startswith(want):
                    pressed = b.window_text(); b.invoke(); return text, pressed
    except Exception as e:
        text = text or f"(读取失败 {e})"
    return text, pressed
prev_cpu = 0.0; status = "timeout"; final_priv = 0.0
while True:
    time.sleep(0.2)
    now = time.time() - t_launch
    ps = tree(proc)
    priv = cpu = 0.0
    for p in ps:
        try:
            priv += p.memory_info().private; t = p.cpu_times(); cpu += t.user + t.system
        except psutil.Error:
            pass
    priv /= 2**20; peak = max(peak, priv); final_priv = priv
    d = max(cpu - prev_cpu, 0.0); prev_cpu = cpu
    samples.append((now, d))
    if d > 0.04:
        last_busy = now
    wins = windows({p.pid for p in ps})
    if wins and t_window is None:
        t_window = now
    if wins and user32.IsHungAppWindow(wins[0]):
        hung += 0.2
    recent = [x for t, x in samples if t > now - 3.0]
    short = [x for t, x in samples if t > now - 1.5]
    pending = [h for h in wins[1:] if h not in handled]
    if pending and now > 2 and sum(short) < 0.15 and len(dialogs) < 5:
        h = pending[0]; handled.add(h)
        tag = f"{app}_{os.path.splitext(os.path.basename(csv_path))[0]}_dialog{len(dialogs) + 1}"
        try: shot(h, os.path.join(shots, tag + ".png"))
        except Exception: pass
        text, pressed = answer(h)
        dialogs.append({"t": round(now, 1), "title": title_of(h), "text": text, "pressed": pressed, "shot": tag + ".png"})
        samples.append((time.time() - t_launch, 1.0)); last_busy = time.time() - t_launch
        continue
    if force and wins and now > 2 and sum(short) < 0.15 and "forced" not in handled:
        try:
            from pywinauto import Desktop
            w = Desktop(backend="uia").window(handle=wins[0])
            for b in w.descendants(control_type="Button"):
                if b.window_text().startswith("Open Anyway"):
                    b.invoke(); handled.add("forced")
                    dialogs.append({"t": round(now, 1), "title": "editor", "text": "文件太大不显示", "pressed": "Open Anyway"})
                    samples.append((time.time() - t_launch, 1.0)); last_busy = time.time() - t_launch
                    break
        except Exception as e:
            print("force failed", e)
        if "forced" in handled:
            continue
    if t_window is not None and now > 3.5 and sum(recent) < 0.3 and not pending:
        status = "idle"; break
    if now > timeout:
        break
    alive = [p for p in ps if p.is_running()]
    if alive:
        last_alive = now
    elif now - last_alive > 3:
        status = "exited"; break

name = f"{app}{'-force' if force else ''}_{os.path.splitext(os.path.basename(csv_path))[0]}"
wins = windows({p.pid for p in tree(proc)})
titles = []
for i, h in enumerate(wins[:4]):
    buf = ctypes.create_unicode_buffer(256); user32.GetWindowTextW(h, buf, 256); titles.append(buf.value)
    try: shot(h, os.path.join(shots, name + ("" if i == 0 else f"_win{i}") + ".png"))
    except Exception as e: print("shot failed", e)
res = {"app": app + ("-force" if force else ""), "file": os.path.basename(csv_path), "size_mb": round(os.path.getsize(csv_path) / 2**20),
       "status": status, "open_s": round(last_busy or 0, 1) if status == "idle" else None,
       "window_s": round(t_window, 1) if t_window else None, "peak_private_mb": round(peak),
       "final_private_mb": round(final_priv), "hung_s": round(hung, 1), "windows": titles, "dialogs": dialogs, "elapsed_s": round(time.time() - t_launch, 1)}
print(json.dumps(res, ensure_ascii=False))
with open(os.path.join(out_dir, "results.jsonl"), "a", encoding="utf-8") as f:
    f.write(json.dumps(res, ensure_ascii=False) + "\n")
# 结束测试进程树（仅限本次启动的进程）：先正常关闭，8 秒内没退出再强制结束
ps = tree(proc)
for h in windows({p.pid for p in ps}):
    user32.PostMessageW(h, 0x0010, 0, 0)
t0 = time.time()
while time.time() - t0 < 8 and any(p.is_running() and p.status() != psutil.STATUS_ZOMBIE for p in ps):
    time.sleep(0.3)
for p in ps[::-1]:
    try: p.kill()
    except psutil.Error: pass
time.sleep(1.5)