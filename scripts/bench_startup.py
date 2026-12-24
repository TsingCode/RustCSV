import subprocess, time, ctypes, sys
exe = sys.argv[1]
user32 = ctypes.windll.user32
def wait_window(pid, timeout=15):
    t0 = time.perf_counter()
    while time.perf_counter() - t0 < timeout:
        found = []
        @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
        def cb(h, l):
            p = ctypes.c_ulong()
            user32.GetWindowThreadProcessId(h, ctypes.byref(p))
            if p.value == pid and user32.IsWindowVisible(h):
                found.append(int(h))
            return True
        user32.EnumWindows(cb, 0)
        if found:
            return found[0], time.perf_counter() - t0
        time.sleep(0.005)
    return None, None
times=[]
for i in range(8):
    proc = subprocess.Popen([exe])
    hwnd, dt = wait_window(proc.pid)
    times.append(dt*1000)
    if hwnd:
        time.sleep(0.15)
        user32.PostMessageW(hwnd, 0x0010, 0, 0)
    try: proc.wait(timeout=5)
    except Exception: proc.kill()
times.sort()
print('runs ms:', [round(t) for t in times], 'min', round(times[0]), 'median', round(times[len(times)//2]))
