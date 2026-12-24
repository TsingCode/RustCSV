"""从 assets/rustcsv.svg 生成 macOS 图标 assets/icon.icns（PNG 条目，无需 macOS 的 iconutil）。
按 macOS 图标规范四周留约 10% 边距。用法：python scripts/make_icns.py"""
import io, struct, os
import resvg_py
from PIL import Image

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
svg = open(os.path.join(root, "assets", "rustcsv.svg"), encoding="utf-8").read()
art = Image.open(io.BytesIO(bytes(resvg_py.svg_to_bytes(svg_string=svg, width=1024, height=1024)))).convert("RGBA")

def icon(size):
    canvas = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
    inner = int(1024 * 0.80)
    canvas.paste(art.resize((inner, inner), Image.LANCZOS), ((1024 - inner) // 2,) * 2)
    img = canvas.resize((size, size), Image.LANCZOS)
    buf = io.BytesIO(); img.save(buf, "PNG"); return buf.getvalue()

# (类型, 像素)：icp4/5/6=16/32/64，ic07/08/09/10=128/256/512/1024，ic11-14 为 @2x
entries = [("icp4", 16), ("icp5", 32), ("icp6", 64), ("ic07", 128), ("ic08", 256), ("ic09", 512),
           ("ic10", 1024), ("ic11", 32), ("ic12", 64), ("ic13", 256), ("ic14", 512)]
body = b""
for t, s in entries:
    data = icon(s)
    body += t.encode() + struct.pack(">I", len(data) + 8) + data
out = os.path.join(root, "assets", "icon.icns")
with open(out, "wb") as f:
    f.write(b"icns" + struct.pack(">I", len(body) + 8) + body)
print(out, os.path.getsize(out), "bytes")
