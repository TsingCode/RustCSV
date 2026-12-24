import resvg_py, io
from PIL import Image
svg = open('assets/rustcsv.svg', encoding='utf-8').read()
png = bytes(resvg_py.svg_to_bytes(svg_string=svg, width=512, height=512))
im = Image.open(io.BytesIO(png)).convert('RGBA')
# crop transparent padding if any
bbox = im.getbbox()
print('bbox', bbox, im.size)
sizes = [256, 128, 64, 48, 32, 24, 16]
imgs = [im.resize((s, s), Image.LANCZOS) for s in sizes]
imgs[0].save('assets/icon.ico', format='ICO', sizes=[(s, s) for s in sizes], append_images=imgs[1:])
import os
print(os.path.getsize('assets/icon.ico'))
im.resize((128,128)).save('../outputs/rustcsv/icon_preview.png')
