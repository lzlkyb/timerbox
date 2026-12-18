"""互动动作图去背景 + 统一画布归一化。

输入：docs/hezi/_gen/hezi-<state>.png（2048 纯平浅灰底 RGB）
输出：docs/hezi/hezi-baby-<state>.png（1024x1024 RGBA 透明，与主图 hezi-baby.png 同尺寸、同基线）

处理思路与 _cutout_main.py 一致：
1) 估计边框背景色，按颜色距离得到 bg_like；
2) 从边界 BFS 连通域得到真实背景（不全局删色，保护奶白衣物）；
3) 浅灰低色度「光晕」像素块若贴着背景（3px 膨胀内）则吸收为背景，迭代收敛；
4) 前景小碎块清理，仅保留主体连通域；
5) 贴背景 1px 的过渡带按色差做半透明羽化，边缘去污防灰边。
"""

import sys
from collections import deque

import numpy as np
from PIL import Image

ROOT = r"D:/AItool/winapp/timerbox/docs/hezi"
GEN = ROOT + "/_gen"

STATES = ["click", "success", "error", "rest", "wave"]

# 与主图 hezi-baby.png 对齐的归一化参数（实测 hezi-baby.png：alpha bbox 高 904、底边 y=964、画布 1024）
MAIN_CANVAS = 1024
MAIN_CHAR_HEIGHT = 904
MAIN_BASELINE = 964


def bfs_bg(mask, seeds):
    """在 mask 上从 seeds 做 4 邻域 BFS，返回可达 bool 掩码。"""
    h, w = mask.shape
    reach = np.zeros((h, w), dtype=bool)
    flat_mask = mask.ravel()
    flat_reach = reach.ravel()
    dq = deque()
    for x, y in seeds:
        i = y * w + x
        if flat_mask[i] and not flat_reach[i]:
            flat_reach[i] = True
            dq.append(i)
    while dq:
        i = dq.popleft()
        x = i % w
        y = i // w
        if x > 0:
            j = i - 1
            if flat_mask[j] and not flat_reach[j]:
                flat_reach[j] = True
                dq.append(j)
        if x < w - 1:
            j = i + 1
            if flat_mask[j] and not flat_reach[j]:
                flat_reach[j] = True
                dq.append(j)
        if y > 0:
            j = i - w
            if flat_mask[j] and not flat_reach[j]:
                flat_reach[j] = True
                dq.append(j)
        if y < h - 1:
            j = i + w
            if flat_mask[j] and not flat_reach[j]:
                flat_reach[j] = True
                dq.append(j)
    return reach


def dilate(mask, radius):
    """方形膨胀，纯 numpy 位移实现。"""
    out = mask.copy()
    for dy in range(-radius, radius + 1):
        for dx in range(-radius, radius + 1):
            if dx == 0 and dy == 0:
                continue
            src = mask
            shifted = np.zeros_like(mask)
            ys = slice(max(dy, 0), mask.shape[0] + min(dy, 0))
            yd = slice(max(-dy, 0), mask.shape[0] + min(-dy, 0))
            xs = slice(max(dx, 0), mask.shape[1] + min(dx, 0))
            xd = slice(max(-dx, 0), mask.shape[1] + min(-dx, 0))
            shifted[yd, xd] = src[ys, xs]
            out |= shifted
    return out


def label_components(mask):
    """对 mask 做 4 邻域连通域标记，返回 [(id, size, pixels_y, pixels_x)] 的列表与 label 图。"""
    h, w = mask.shape
    labels = np.zeros((h, w), dtype=np.int32)
    flat_mask = mask.ravel()
    flat_labels = labels.ravel()
    comps = []
    cur = 0
    idxs = np.flatnonzero(flat_mask)
    for start in idxs:
        if flat_labels[start] != 0:
            continue
        cur += 1
        dq = deque([int(start)])
        flat_labels[start] = cur
        cnt = 0
        ys = []
        xs = []
        while dq:
            i = dq.popleft()
            cnt += 1
            x = i % w
            y = i // w
            ys.append(y)
            xs.append(x)
            if x > 0:
                j = i - 1
                if flat_mask[j] and flat_labels[j] == 0:
                    flat_labels[j] = cur
                    dq.append(j)
            if x < w - 1:
                j = i + 1
                if flat_mask[j] and flat_labels[j] == 0:
                    flat_labels[j] = cur
                    dq.append(j)
            if y > 0:
                j = i - w
                if flat_mask[j] and flat_labels[j] == 0:
                    flat_labels[j] = cur
                    dq.append(j)
            if y < h - 1:
                j = i + w
                if flat_mask[j] and flat_labels[j] == 0:
                    flat_labels[j] = cur
                    dq.append(j)
        comps.append((cur, cnt, np.array(ys), np.array(xs)))
    return labels, comps


def cutout(rgb_path, out_path):
    im = Image.open(rgb_path).convert("RGB")
    arr = np.asarray(im).astype(np.float32)
    h, w, _ = arr.shape

    # 1) 边框背景色估计
    border = np.concatenate(
        [arr[0, :], arr[-1, :], arr[:, 0], arr[:, -1]], axis=0
    )
    bg_ref = np.median(border, axis=0)
    print(" bg_ref", bg_ref)

    dist = np.sqrt(((arr - bg_ref) ** 2).sum(axis=2))
    # 贴边采样：背景带极轻微渐变，用「接近背景色且低色度」判 bg_like
    mx = arr.max(axis=2)
    mn = arr.min(axis=2)
    chroma = mx - mn
    bg_like = (dist < 30.0) & (chroma < 30.0)

    seeds = []
    for x in range(0, w, 8):
        seeds.append((x, 0))
        seeds.append((x, h - 1))
    for y in range(0, h, 8):
        seeds.append((0, y))
        seeds.append((w - 1, y))
    bg = bfs_bg(bg_like, seeds)
    print(" bg px", int(bg.sum()))

    # 2) 光晕：浅灰低色度像素块，贴着背景则吸收为背景（迭代 4 轮）
    halo = (~bg) & (mx >= 185) & (mx <= 236) & (chroma <= 24)

    for _ in range(4):
        near = dilate(bg, 3)
        halo_mask = halo & (~bg)
        if not halo_mask.any():
            break
        labels, comps = label_components(halo_mask)
        removed = 0
        for cid, cnt, ys, xs in comps:
            if near[ys, xs].any():
                bg[ys, xs] = True
                halo[ys, xs] = False
                removed += cnt
        print(" halo pass removed", removed)
        if removed == 0:
            break

    # 3) 前景连通域：仅保留 >= 500 px 的块
    fg_mask = ~bg
    labels, comps = label_components(fg_mask)
    keep = np.zeros_like(bg)
    for cid, cnt, ys, xs in comps:
        print(" fg comp", cid, cnt)
        if cnt >= 500:
            keep[ys, xs] = True
    bg = ~keep

    # 4) 羽化 alpha：贴背景 1px 的像素按距离背景色差做软 alpha
    edge = dilate(bg, 1) & (~bg)
    TH = 34.0
    a = np.full((h, w), 255, dtype=np.float32)
    a[bg] = 0.0
    soft = np.clip((dist - 5.0) / (TH - 5.0), 0.0, 1.0) * 255.0
    a[edge & (dist < TH)] = soft[edge & (dist < TH)]

    alpha = a
    out = np.zeros((h, w, 4), dtype=np.uint8)
    out[..., :3] = arr.astype(np.uint8)
    out[..., 3] = alpha.astype(np.uint8)

    # 5) 边缘去污：半透明像素 RGB 取邻近不透明像素均值
    opaque = alpha >= 245
    semi = (alpha > 0) & (alpha < 245)
    sy, sx = np.nonzero(semi)
    for y, x in zip(sy, sx):
        y0, y1 = max(0, y - 3), min(h, y + 4)
        x0, x1 = max(0, x - 3), min(w, x + 4)
        win = opaque[y0:y1, x0:x1]
        if win.any():
            px = arr[y0:y1, x0:x1][win]
            out[y, x, :3] = px.mean(axis=0).astype(np.uint8)

    rgba = Image.fromarray(out, "RGBA")
    rgba.save(ROOT + "/_gen/_cut_" + out_path.split("/")[-1])
    print(" saved", out_path, "bbox", rgba.getbbox())
    return rgba


def normalize(rgba, out_name):
    """裁切 -> 按角色高度缩放到与主图一致 -> 底部基线对齐到 1024 画布。"""
    bbox = rgba.getbbox()
    piece = rgba.crop(bbox)
    target_h = MAIN_CHAR_HEIGHT
    scale = target_h / piece.height
    new_w = int(round(piece.width * scale))
    piece = piece.resize((new_w, target_h), Image.LANCZOS)
    canvas = Image.new("RGBA", (MAIN_CANVAS, MAIN_CANVAS), (0, 0, 0, 0))
    x = (MAIN_CANVAS - new_w) // 2
    y = MAIN_BASELINE - target_h
    canvas.paste(piece, (x, y), piece)
    canvas.save(ROOT + "/" + out_name)
    print(" normalized", out_name, "piece", piece.size, "at", (x, y), "alpha bbox", canvas.getbbox())


def main():
    for state in STATES:
        src = f"{GEN}/hezi-{state}.png"
        print("==", state)
        rgba = cutout(src, f"{GEN}/hezi-baby-{state}.png")
        normalize(rgba, f"hezi-baby-{state}.png")


if __name__ == "__main__":
    if len(sys.argv) > 1:
        STATES[:] = sys.argv[1:]
    main()
