#!/usr/bin/env python3
"""Tile PNGs into one contact sheet: sheet.py out.png columns scale in1.png in2.png ..."""
import sys
from PIL import Image

out, cols, scale = sys.argv[1], int(sys.argv[2]), float(sys.argv[3])
imgs = [Image.open(p).convert("RGB") for p in sys.argv[4:]]
w, h = (int(imgs[0].width * scale), int(imgs[0].height * scale))
rows = (len(imgs) + cols - 1) // cols
sheet = Image.new("RGB", (w * cols, h * rows))
for i, im in enumerate(imgs):
    sheet.paste(im.resize((w, h), Image.LANCZOS), ((i % cols) * w, (i // cols) * h))
sheet.save(out)
print(out, sheet.size)
