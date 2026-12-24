"""生成对比测试用的 CSV（订单数据：中文、带引号/逗号字段），三档大小：
    S  100 万行（约 120MB，Excel 行数上限以内）
    M  约 1GB（约 870 万行）
    L  约 5GB（M 的数据重复 5 次）
用法：python scripts/gen_bench_csv.py [输出目录，默认 target/bench]"""
import os, sys, subprocess
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(root, "target", "bench")
os.makedirs(out, exist_ok=True)
gen = os.path.join(root, "gen_test_csv.py")
M = os.path.join(out, "bench_M_1GB.csv")
if not os.path.exists(M):
    subprocess.run([sys.executable, gen, "8700000", M], check=True)
S = os.path.join(out, "bench_S_1M_rows.csv")
if not os.path.exists(S):
    with open(M, "rb") as src, open(S, "wb") as dst:
        for i, line in enumerate(src):
            if i > 1_000_000:
                break
            dst.write(line)
L = os.path.join(out, "bench_L_5GB.csv")
if not os.path.exists(L):
    with open(M, "rb") as src:
        header = src.readline()
        body_start = src.tell()
    with open(L, "wb") as dst:
        dst.write(header)
        for _ in range(5):
            with open(M, "rb") as src:
                src.seek(body_start)
                while chunk := src.read(64 << 20):
                    dst.write(chunk)
for p in (S, M, L):
    with open(p, "rb") as f:
        rows = sum(buf.count(b"\n") for buf in iter(lambda: f.read(64 << 20), b"")) - 1
    print(f"{os.path.basename(p)}: {os.path.getsize(p) / 2**20:.0f} MB, {rows:,} 行")
