"""盒仔玥玥 256 像素动作精灵图：去背景 + 统一画布归一化。

输入：docs/hezi/_gen/pet-raw/*.png（4096/5632 宽纯平浅灰底 RGB，横向多帧）
输出：design-prototype/task-flow/pet-assets/<name>.png（每格 256x256 RGBA 透明）

与现有 256 素材保持同一规范：站立时角色高 228px、脚底基线 y=241、四周留透明安全边距，
多人一行时不裁切。

比例：各张原稿出图大小不一（坐姿、躺姿的图以前会被整张放大到 228 高，头比站姿大
两到四成），所以不按包围盒高度缩放，改按「头发最大连通块面积的平方根」——它和姿势、
朝向无关，同一个人在哪张图里都应一样大。以待机循环为基准，其余动作对齐到它。

水平锚点（ANCHORS）：默认用脚底质心，伸手、举手时身体不再被包围盒带偏；两脚会
交替离地或错开的动作用躯干中轴；躺姿、翻滚没有稳定的脚底，保留包围盒居中。

用法：
  python docs/hezi/_cutout_pet.py           # 处理全部已生成动作，并从待机首帧裁头像
  python docs/hezi/_cutout_pet.py idle      # 只处理指定动作 key
"""

import sys
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parent
GEN = ROOT / "_gen" / "pet-raw"
OUT = ROOT.parent.parent / "design-prototype" / "task-flow" / "pet-assets"

CELL = 256
CHAR_H = 228
BASELINE = 241
AVATAR = 144

# 每张图页面按多少帧播放（design-prototype/task-flow/petClips.ts）。切出来的帧数对不上，
# 动画就会跳帧或串帧，所以对不上就不出图。
EXPECTED_FRAMES = {
    "idle-loop.png": 6, "walk-loop.png": 8, "greet-wave.png": 6, "bye-wave.png": 6, "listen.png": 6,
    "think-read.png": 6, "point-guide.png": 6, "wait-confirm.png": 6, "celebrate.png": 6, "concerned.png": 6,
    "sleep.png": 6, "stretch.png": 6, "sit-toy.png": 8, "roll-play.png": 8, "hand-suck.png": 6,
}

# 水平锚点。没列出的都用脚底质心。
ANCHORS = {
    "walk-loop.png": "axis",  # 迈步时两脚交替离地，脚底质心会跟着摆
    "think-read.png": "axis",  # 有一帧两脚错开
    "sit-toy.png": "axis",  # 坐着玩，腿会动，手边还有玩具
    "sleep.png": "bbox",  # 躺姿
    "roll-play.png": "bbox",  # 翻滚帧朝向一直在变
}
# 待机原稿不在时沿用的头发基准（站立身高 228px 时量得的值）
HAIR_FALLBACK = 57.0

sys.path.insert(0, str(ROOT))
import _cutout_actions as base  # noqa: E402


def find_frame_boxes(arr):
    """按背景色距离>30 的前景列，返回每帧 (x0,y0,x1,y1) bbox 列表。"""
    bg = np.median(
        np.concatenate([arr[0:30].reshape(-1, 3), arr[-30:].reshape(-1, 3)]), axis=0
    )
    dist = np.sqrt(((arr - bg) ** 2).sum(axis=2))
    fg = dist > 30
    h, w = fg.shape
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
        if merged and r[0] - merged[-1][1] < 20:
            merged[-1] = (merged[-1][0], r[1])
        else:
            merged.append(r)
    merged = [r for r in merged if r[1] - r[0] > 50]
    boxes = []
    for x0, x1 in merged:
        sub = fg[:, x0 : x1 + 1]
        rows = np.nonzero(sub.any(axis=1))[0]
        boxes.append((x0, int(rows.min()), x1 + 1, int(rows.max()) + 1))
    return boxes, tuple(bg)


def cut_frame(sheet, box, bg_ref):
    """抠出单帧 RGBA（返回按 bbox 裁好的图）。"""
    pad = 36
    x0, y0, x1, y1 = box
    bx = (
        max(0, x0 - pad),
        max(0, y0 - pad),
        min(sheet.width, x1 + pad),
        min(sheet.height, y1 + pad),
    )
    region = sheet.crop(bx)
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
        y0_, y1_ = max(0, y - 3), min(h, y + 4)
        x0_, x1_ = max(0, x - 3), min(w, x + 4)
        win = opaque[y0_:y1_, x0_:x1_]
        if win.any():
            px = arr[y0_:y1_, x0_:x1_][win]
            out[y, x, :3] = px.mean(axis=0).astype(np.uint8)

    rgba = Image.fromarray(out, "RGBA")
    return rgba.crop(rgba.getbbox())


def hair_root(piece):
    """头发最大连通块面积的平方根：与姿势、朝向无关的「头有多大」。量不出来返回 nan。"""
    arr = np.asarray(piece)
    rgb = arr[..., :3].astype(np.float32)
    r, g = rgb[..., 0], rgb[..., 1]
    mx = rgb.max(axis=2)
    chroma = mx - rgb.min(axis=2)
    hair = (arr[..., 3] > 200) & (r > g + 14) & (g > rgb[..., 2]) & (r < 170) & (chroma > 30) & (mx < 175)
    _, comps = base.label_components(hair)
    if not comps:
        return float("nan")
    return float(max(cnt for _, cnt, _, _ in comps)) ** 0.5


def anchor_x(piece, anchor):
    """帧的水平锚点 x（原稿像素）。bbox：包围盒中心；feet：脚底质心；axis：躯干中轴。"""
    mask = np.asarray(piece)[..., 3] > 128
    ys, xs = np.nonzero(mask)
    if len(xs) == 0:
        return piece.width / 2
    x0, x1, y0, y1 = xs.min(), xs.max(), ys.min(), ys.max()
    if anchor == "bbox":
        return (x0 + x1) / 2
    h = y1 - y0 + 1
    if anchor == "feet":
        fx = np.nonzero(mask[max(y0, y1 - int(h * 0.07) + 1) : y1 + 1])[1]
        return float(fx.mean()) if len(fx) else (x0 + x1) / 2
    prof = []
    for y in range(y0 + int(h * 0.3), y0 + int(h * 0.75)):
        row = np.nonzero(mask[y])[0]
        if len(row):
            prof.append(row.mean())
    return float(np.median(prof)) if prof else (x0 + x1) / 2


def jitter(sheet, n, name):
    """对齐后还剩多少抖动：头部、脚底、躯干中轴在各帧之间的水平极差（格内像素）。"""
    arr = np.asarray(sheet)[..., 3] > 128
    cols = []
    for i in range(n):
        sub = arr[:, i * CELL : (i + 1) * CELL]
        ys = np.nonzero(sub)[0]
        if not len(ys):
            raise SystemExit(f"{name}: 第 {i + 1} 帧是空的，先检查原稿是不是被切出了空格")
        y0, y1, h = ys.min(), ys.max(), ys.max() - ys.min() + 1
        head = np.nonzero(sub[y0 : y0 + 16])[1].mean()
        feet = np.nonzero(sub[max(y0, y1 - 15) : y1 + 1])[1].mean()
        prof = [np.nonzero(sub[y])[0].mean() for y in range(y0 + int(h * 0.3), y0 + int(h * 0.75)) if sub[y].any()]
        cols.append((head, feet, float(np.median(prof))))
    a = np.array(cols)
    return a.max(axis=0) - a.min(axis=0)


def build_sheet(pieces, out_name, scale=None, anchor=None):
    """把若干帧 RGBA 排成每格 CELL×CELL 的横向透明精灵图。

    scale 不给时按头发基准算；一张图里各帧用同一个比例，人不会忽大忽小。
    每帧的锚点落在格子中线上，最低点落在 BASELINE；最宽帧不超过 CELL-4，防止躺姿被裁。
    """
    anchor = anchor or ANCHORS.get(out_name, "feet")
    if scale is None:
        ref = float(np.nanmedian([hair_root(p) for p in pieces]))
        if not ref or ref != ref:
            raise SystemExit(f"{out_name}: 量不到头发，没法定比例")
        scale = hair_reference() / ref

    n = len(pieces)
    expected = EXPECTED_FRAMES.get(out_name)
    if expected is not None and n != expected:
        raise SystemExit(
            f"{out_name}: 切出 {n} 帧，页面按 {expected} 帧播放。先核对原稿的帧数，没有出图"
        )
    sheet = Image.new("RGBA", (CELL * n, CELL), (0, 0, 0, 0))
    for i, p in enumerate(pieces):
        f = scale
        if p.width * f > CELL - 4:
            # 极宽帧（如躺姿）按格子宽度约束再缩
            f = (CELL - 4) / p.width
        nw = max(1, int(round(p.width * f)))
        nh = max(1, int(round(p.height * f)))
        q = p.resize((nw, nh), Image.LANCZOS)
        x = i * CELL + int(round(CELL / 2 - anchor_x(p, anchor) * f))
        # 锚点再准也不能出格子
        x = int(np.clip(x, i * CELL + 2, (i + 1) * CELL - 2 - nw))
        y = BASELINE - nh
        sheet.paste(q, (x, y), q)
    # 先量再存：有空帧就不留半成品
    head, feet, axis = jitter(sheet, n, out_name)
    sheet.save(OUT / out_name)
    print(
        f" saved {out_name} {sheet.size} frames={n} scale={scale:.4f} anchor={anchor}"
        f" 残余抖动 头={head:.1f} 脚={feet:.1f} 躯干={axis:.1f}px"
    )
    return sheet


_pieces = {}


def load_pieces(raw_name):
    """抠出一张原稿的全部帧。结果缓存：待机原稿会被当作比例基准反复用到。"""
    if raw_name not in _pieces:
        raw = Image.open(GEN / raw_name).convert("RGB")
        boxes, bg = find_frame_boxes(np.asarray(raw).astype(np.float32))
        print(f"== {raw_name}: {len(boxes)} frames")
        _pieces[raw_name] = [cut_frame(raw, b, bg) for b in boxes]
    return _pieces[raw_name]


def hair_reference():
    """待机循环缩放到站立身高 228px 时，头发连通块的平方根有多大。"""
    if not (GEN / "idle-loop.png").exists():
        print(f" 找不到待机原稿，头发基准沿用 {HAIR_FALLBACK}")
        return HAIR_FALLBACK
    pieces = load_pieces("idle-loop.png")
    ref_scale = CHAR_H / float(np.median([p.height for p in pieces]))
    return float(np.nanmedian([hair_root(p) for p in pieces])) * ref_scale


def process_single(raw_name, out_name, frame_pick=None, anchor=None):
    pieces = load_pieces(raw_name)
    if frame_pick is not None:
        pieces = [pieces[i] for i in frame_pick]
    return build_sheet(pieces, out_name, anchor=anchor)


def build_avatar(piece):
    """从待机循环首帧裁头像：头顶到衣领，输出 AVATAR×AVATAR，和首页人物同一套素材。"""
    mask = np.asarray(piece)[..., 3] > 128
    # 头部：头顶（包围盒顶）往下到身高 42% 处，下巴在里头、衣领在外头
    hx = np.nonzero(mask[: int(piece.height * 0.42)])[1]
    side = int(round((hx.max() - hx.min() + 1) * 1.22))
    left = int(round((hx.min() + hx.max()) / 2 - side / 2))
    square = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    # 头顶留一点空，别贴着边
    square.paste(piece, (-left, -int(round(side * 0.05))), piece)
    square.resize((AVATAR, AVATAR), Image.LANCZOS).save(OUT / "avatar.png")
    print(f" saved avatar.png {AVATAR}x{AVATAR}（裁自待机首帧）")


def main():
    which = sys.argv[1:] if len(sys.argv) > 1 else None

    def want(k):
        return which is None or k in which

    # 核心 1：待机循环（6 帧）
    if want("idle"):
        process_single("idle-loop.png", "idle-loop.png")
        build_avatar(load_pieces("idle-loop.png")[0])

    # 核心 1：走路循环（8 帧 = 左抬 4 帧 + 右抬 4 帧）
    if want("walk"):
        pieces = []
        for raw in ("walk-left-4.png", "walk-right-4.png"):
            pieces += load_pieces(raw)
        # 左右两套放进同一张图，比例和锚点一起算
        build_sheet(pieces, "walk-loop.png")

    # 核心 1：单张原稿直接转 256 精灵图
    singles = {
        "greet": ("greet-wave.png", "greet-wave.png"),
        "bye": ("bye-wave.png", "bye-wave.png"),
        "listen": ("listen.png", "listen.png"),
        "think": ("think-read.png", "think-read.png"),
        "point": ("point-guide.png", "point-guide.png"),
        "wait": ("wait-confirm.png", "wait-confirm.png"),
        "celebrate": ("celebrate.png", "celebrate.png"),
        "concerned": ("concerned.png", "concerned.png"),
    }
    for key, (raw, out) in singles.items():
        if want(key):
            process_single(raw, out)

    # 趣味 2：多张原稿拼成一张精灵图
    if want("sit-toy"):
        pieces = []
        for raw in ("sit-toy-a.png", "sit-toy-b.png"):
            pieces += load_pieces(raw)
        build_sheet(pieces, "sit-toy.png")

    if want("roll-play"):
        pieces = []
        for raw in ("roll-play-a.png", "roll-play-b.png"):
            pieces += load_pieces(raw)
        build_sheet(pieces, "roll-play.png")

    if want("sleep"):
        process_single("sleep.png", "sleep.png")
    if want("hand-suck"):
        process_single("hand-suck.png", "hand-suck.png")
    if want("stretch"):
        process_single("stretch-2.png", "stretch.png")


if __name__ == "__main__":
    main()
