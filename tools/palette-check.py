#!/usr/bin/env python3
"""Checks the chart colour sets of style.css: simulates colour blindness (Machado 2009, full strength)
and prints the closest pair of colours of each set in each view. Exits 1 if a pair is too close."""
import re, sys, itertools, math

CSS = open(__file__.rsplit("/", 2)[0] + "/crates/dashboard/ui/style.css").read()
sets = {"normal": dict(re.findall(r"^\.chart \.c(\d|other) \{ --c:(#\w{6});", CSS.replace("} .chart", "}\n.chart"), re.M))}
for key in ("rg", "by", "grey"):
    pal = dict(sets["normal"])
    pal.update(re.findall(r'\[data-palette="%s"\] \.chart \.c(\d|other) \{ --c:(#\w{6});' % key, CSS))
    sets[key] = pal

MATS = {  # linear RGB matrices, full strength
    "protan": [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]],
    "deutan": [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]],
    "tritan": [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]],
}
lin = lambda c: c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
def rgb(h): return [lin(int(h[i:i + 2], 16) / 255) for i in (1, 3, 5)]
def lab(l):
    x = 0.4124 * l[0] + 0.3576 * l[1] + 0.1805 * l[2]; y = 0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]; z = 0.0193 * l[0] + 0.1192 * l[1] + 0.9505 * l[2]
    f = lambda t: t ** (1 / 3) if t > 0.008856 else 7.787 * t + 16 / 116
    fx, fy, fz = f(x / 0.9505), f(y), f(z / 1.089)
    return (116 * fy - 16, 500 * (fx - fy), 200 * (fy - fz))
def sim(h, view):
    l = rgb(h)
    if view == "grey":
        y = 0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]; return lab([y, y, y])
    if view == "normal": return lab(l)
    m = MATS[view]; return lab([max(0, min(1, sum(m[i][j] * l[j] for j in range(3)))) for i in range(3)])

NEED = {"normal": ("normal",), "rg": ("protan", "deutan"), "by": ("tritan",), "grey": ("grey",)}
MIN = {"grey": 7}  # lightness steps only: eight steps in one band, so closer by nature
bad = False
for name, pal in sets.items():
    for view in NEED[name]:
        d = sorted((math.dist(sim(pal[a], view), sim(pal[b], view)), a, b) for a, b in itertools.combinations(pal, 2))
        flag = "" if d[0][0] >= MIN.get(name, 12) else "  TOO CLOSE"
        bad |= bool(flag)
        print(f"{name:7} seen as {view:7} closest pair c{d[0][1]} c{d[0][2]}: {d[0][0]:.1f}{flag}")
sys.exit(1 if bad else 0)
