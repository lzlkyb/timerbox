"""互动动作精灵图去背景 + 切帧 + 归一化。

输入：docs/hezi/_gen/hezi-<state>-sheet.png（4096x1024 纯平浅灰底 RGB，横向 3 帧）
输出：docs/hezi/hezi-baby-<state>-sheet.png（3 格 1024x1024 RGBA 透明，底部基线对齐）

与 _cutout_actions.py 同一套抠图思路；每帧按整张图统一的缩放比缩放到主图角色高度 904，
底部对齐到基线 y=964，水平居中于各自格子，保证各帧尺寸一致、比例与主图一致。
"""

import sys
from collections import deque

import numpy as np
from PIL import Image

import _cutout_actions as base

ROOT = base.ROOT
GEN = base.GEN

STATES = ["click", "success", "error", "rest"]


def find_frames(arr):
    """按与背景色的距离定位 3 帧的 bbox。"""
    h, w, _ = arr.shape
    bg = np.median(
        np.concatenate([arr[0:40].reshape(-1, 3), arr[-40:].reshape(-1, 3)]), axis=0
    )
    dist = np.sqrt(((arr - bg) ** 2).sum(axis=2))
    fg = dist > 30
    cols = fg.any(axis=0)
    runs = []
    s = None
    for x in range(w):
        if cols[x] and s is None:
            s = x
        elif not cols[x] and s is not None:
            runs.append((s, x - 1))
            s = None
    if s is not None:
        runs.append((s, w - 1))
    merged = []
    for r in runs:
        if merged and r[0] - merged[-1][1] < 40:
            merged[-1] = (merged[-1][0], r[1])
        else:
            merged.append(r)
    merged = [r for r in merged if r[1] - r[0] > 100]
    frames = []
    for x0, x1 in merged:
        sub = fg[:, x0 : x1 + 1]
        rows = np.nonzero(sub.any(axis=1))[0]
        frames.append((x0, int(rows.min()), x1 + 1, int(rows.max()) + 1))
    return frames, bg


def cutout_frame(sheet_rgb, box, bg_ref):
    """对单帧区域做 抠图，返回 RGBA（等于该区域尺寸）。"""
    x0, y0, x1, y1 = box
    region = sheet_rgb.crop(box)
    arr = np.asarray(region).astype(np.float32)
    h, w, _ = arr.shape

    dist = np.sqrt(((arr - bg_ref) ** 2).sum(axis=2))
    mx = arr.max(axis=2)
    mn = arr.min(axis=2)
    chroma = mx - mn
    bg_like = (dist < 32.0) & (chroma < 32.0)

    seeds = []
    for x in range(0, w, 4):
        seeds.append((x, 0))
        seeds.append((x, h - 1))
    for y in range(0, h, 4):
        seeds.append((0, y))
        seeds.append((w - 1, y))
    bg = base.bfs_bg(bg_like, seeds)

    halo = (~bg) & (mx >= 185) & (mx <= 238) & (chroma <= 24)
    for _ in range(4):
        near = base.dilate(bg, 3)
        halo_mask = halo & (~bg)
        if not halo_mask.any():
            break
        labels, comps = base.label_components(halo_mask)
        removed = 0
        for cid, cnt, ys, xs in comps:
            if near[ys, xs].any():
                bg[ys, xs] = True
                halo[ys, xs] = False
                removed += cnt
        if removed == 0:
            break

    fg_mask = ~bg
    labels, comps = base.label_components(fg_mask)
    keep = np.zeros_like(bg)
    for cid, cnt, ys, xs in comps:
        if cnt >= 500:
            keep[ys, xs] = True
    bg = ~keep

    edge = base.dilate(bg, 1) & (~bg)
    TH = 34.0
    a = np.full((h, w), 255, dtype=np.float32)
    a[bg] = 0.0
    soft = np.clip((dist - 5.0) / (TH - 5.0), 0.0, 1.0) * 255.0
    a[edge & (dist < TH)] = soft[edge & (dist < TH)]

    out = np.zeros((h, w, 4), dtype=np.uint8)
    out[..., :3] = arr.astype(np.uint8)
    out[..., 3] = a.astype(np.uint8)

    opaque = a >= 245
    semi = (a > 0) & (a < 245)
    sy, sx = np.nonzero(semi)
    for y, x in zip(sy, sx):
        y0, y1 = max(0, y - 3), min(h, y + 4)
        x0, x1 = max(0, x - 3), min(w, x + 4)
        win = opaque[y0:y1, x0:x1]
        if win.any():
            px = arr[y0:y1, x0:x1][win]
            out[y, x, :3] = px.mean(axis=0).astype(np.uint8)

    return Image.fromarray(out, "RGBA")


def normalize_sheet(pieces, sheet_y1s, out_name):
    """统一缩放比（按中位高度），保留各帧在原始精灵图中的相对离地高度。"""
    bbox_list = [p.getbbox() for p in pieces]
    cropped = [p.crop(b) for p, b in zip(pieces, bbox_list)]
    heights = [c.height for c in cropped]
    med_h = float(np.median(heights))
    scale = base.MAIN_CHAR_HEIGHT / med_h

    ground_y = max(sheet_y1s)
    cell = base.MAIN_CANVAS
    sheet = Image.new("RGBA", (cell * len(cropped), cell), (0, 0, 0, 0))
    for i, (piece, y1) in enumerate(zip(cropped, sheet_y1s)):
        new_w = int(round(piece.width * scale))
        new_h = int(round(piece.height * scale))
        lift = int(round((ground_y - y1) * scale))
        piece = piece.resize((new_w, new_h), Image.LANCZOS)
        x = i * cell + (cell - new_w) // 2
        y = base.MAIN_BASELINE - new_h - lift
        sheet.paste(piece, (x, y), piece)
        print(
            "  frame", i, "orig h", heights[i], "->", (new_w, new_h),
            "lift", lift, "at", (x - i * cell, y),
        )
    sheet.save(ROOT + "/" + out_name)
    print(" saved", out_name, sheet.size)


def main():
    for state in STATES:
        src = f"{GEN}/hezi-{state}-sheet.png"
        print("==", state)
        sheet = Image.open(src).convert("RGB")
        arr = np.asarray(sheet).astype(np.float32)
        frames, bg = find_frames(arr)
        print(" frames", frames, "bg", bg)
        pieces = []
        for i, f in enumerate(frames):
            pad = 36
            x0, y0, x1, y1 = f
            box = (max(0, x0 - pad), max(0, y0 - pad), min(sheet.width, x1 + pad), min(sheet.height, y1 + pad))
            pieces.append(cutout_frame(sheet, box, bg))
        normalize_sheet(pieces, [f[3] for f in frames], f"hezi-baby-{state}-sheet.png")


if __name__ == "__main__":
    if len(sys.argv) > 1:
        STATES[:] = sys.argv[1:]
    main()
