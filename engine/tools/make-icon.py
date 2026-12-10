#!/usr/bin/env python3
"""Draws the app icon: two merging blobs, lit from the upper left.

Writes desktop/assets/icon.ico (for the .exe and the tray), icon.png (256 px)
and icon-64.rgba (raw RGBA for the settings window's title bar).

    python3 tools/make-icon.py
"""
import pathlib
import numpy as np
from PIL import Image

OUT = pathlib.Path(__file__).resolve().parent.parent / "desktop" / "assets"
# x, y, radius in a unit square, y down.
BALLS = [(0.37, 0.61, 0.255), (0.68, 0.34, 0.165)]
COOL = np.array([0.91, 0.14, 0.10])
HOT = np.array([1.00, 0.69, 0.10])
LIGHT = np.array([-0.45, -0.60, 0.66])
LIGHT = LIGHT / np.linalg.norm(LIGHT)


def render(size, ss=4):
    n = size * ss
    y, x = (np.mgrid[0:n, 0:n] + 0.5) / n
    d2 = [(x - bx) ** 2 + (y - by) ** 2 for bx, by, _ in BALLS]

    def field(z2):
        return sum((r * r / np.maximum(d + z2, 1e-9)) ** 2 for d, (_, _, r) in zip(d2, BALLS))

    f = field(0.0)
    # The surface is where the 3D field equals 1; find its height by bisection.
    lo, hi = np.zeros((n, n)), np.full((n, n), 0.5)
    for _ in range(24):
        mid = (lo + hi) / 2
        inside = field(mid * mid) > 1.0
        lo, hi = np.where(inside, mid, lo), np.where(inside, hi, mid)
    h = np.where(f > 1.0, lo, 0.0)
    gy, gx = np.gradient(h, 1.0 / n)
    # The slope is vertical at the silhouette; cap it so the rim stays smooth.
    g = np.hypot(gx, gy)
    k = np.minimum(1.0, 6.0 / np.maximum(g, 1e-9))
    gx, gy = gx * k, gy * k
    nrm = np.dstack([-gx, -gy, np.ones_like(h)])
    nrm /= np.linalg.norm(nrm, axis=2, keepdims=True)
    ndl = nrm @ LIGHT
    heat = np.clip(1.25 - y * 1.45 + 0.2 * (x - 0.5), 0.0, 1.0)[..., None]
    base = COOL * (1 - heat) + HOT * heat
    col = base * (0.30 + 0.80 * np.clip(ndl * 0.5 + 0.5, 0, 1)[..., None])
    half = LIGHT + np.array([0.0, 0.0, 1.0])
    half /= np.linalg.norm(half)
    col += 0.55 * np.clip(nrm @ half, 0, 1)[..., None] ** 40
    col += np.array([1.0, 0.82, 0.54]) * 0.30 * (1 - nrm[..., 2:3]) ** 2.5
    edge = 1.5 * ss / n  # antialias over about a pixel and a half
    fc = np.minimum(f, 2.0)  # the field is unbounded at the centres; only its edge matters here
    alpha = np.clip((fc - 1.0) / (np.hypot(*np.gradient(fc, 1.0 / n)) * edge + 1e-9) + 0.5, 0.0, 1.0)
    rgba = np.dstack([np.clip(col, 0, 1) * alpha[..., None], alpha])
    rgba = rgba.reshape(size, ss, size, ss, 4).mean(axis=(1, 3))
    a = rgba[..., 3:4]
    rgb = np.where(a > 1e-6, rgba[..., :3] / np.maximum(a, 1e-6), 0.0)
    out = np.dstack([np.sqrt(np.clip(rgb, 0, 1)), a])
    return Image.fromarray((out * 255 + 0.5).astype(np.uint8), "RGBA")


OUT.mkdir(parents=True, exist_ok=True)
sizes = [16, 20, 24, 32, 40, 48, 64, 256]
images = {s: render(s) for s in sizes}
images[256].save(OUT / "icon.png")
images[256].save(OUT / "icon.ico", sizes=[(s, s) for s in sizes], append_images=[images[s] for s in sizes if s != 256])
(OUT / "icon-64.rgba").write_bytes(images[64].tobytes())
print("wrote", OUT / "icon.ico", (OUT / "icon.ico").stat().st_size, "bytes")
