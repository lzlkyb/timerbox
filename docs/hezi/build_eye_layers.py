"""重建并守卫盒仔玥玥的眼部叠加层（eyes-blink.png / eyes-look.png）。

为什么单独进版本库：
- `docs/hezi/_gen/` 被 .gitignore 忽略，2026-12-23 那次只把 PNG 拷进了 `src/assets/pet/`，
  生成器没进库，导致后来的同学改不了也查不了来源。
- 旧 `build_layers.py` 用「半透明 diff_overlay + 偏心椭圆遮罩」做眼神层，把底图瞳孔透出来形成重影；
  还把 `idle-loop-04`（左眼闭、右眼圆睁的单眼 wink）当成了「双眼半闭」，每次自动眨眼都大小眼跳变。

本脚本直接从**进版本库且未量化**的整身原片生成：
    design-prototype/task-flow/pet-assets/output/frames/idle-loop/idle-loop-01.png  （睁眼基准，等于 body-base）
    design-prototype/task-flow/pet-assets/output/frames/idle-loop/idle-loop-05.png  （双眼真闭眼）

用法（仓库根目录）：
    python -B -X utf8 docs/hezi/build_eye_layers.py            # 重新生成、写入 output/layers 并同步到 src/assets/pet
    python -B -X utf8 docs/hezi/build_eye_layers.py --check    # 只做像素守卫，不改文件（CI/自检用）
"""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

import numpy as np
from PIL import Image

ROOT_DIR = Path(__file__).resolve().parents[2]
FRAMES_DIR = ROOT_DIR / "design-prototype" / "task-flow" / "pet-assets" / "output" / "frames" / "idle-loop"
LAYERS_DIR = ROOT_DIR / "design-prototype" / "task-flow" / "pet-assets" / "output" / "layers"
APP_ASSETS_DIR = ROOT_DIR / "src" / "assets" / "pet"
CELL = 256

# 实测（2026-12-24 像素剖面）：左虹膜本体中心 (113.0, 79.0) 半径 (3.8, 4.6)，右虹膜本体中心 (141.3, 76.0) 半径 (3.6, 4.2)。
# 注意 x88-100 的深棕色是刘海阴影，不是左眼；左眼真实位置在 x109-117。
IRIS_GEOMETRY = [
    # (iris_cx, iris_cy, iris_rx, iris_ry, patch_cy, patch_rx, patch_ry)
    (113.0, 79.0, 3.8, 4.6, 78.5, 10.6, 9.5),
    (141.3, 76.0, 3.6, 4.2, 75.5, 10.6, 9.0),
]
GAZE_SHIFT_PX = 3.2   # 110px 舞台下约 1.4px 位移，清晰可辨且不越出眼眶
HALF_LIFT_PX = 4.5    # 闭眼睫毛线上移量 → 无瞳孔、左右对称的半月过渡帧

# 眼神帧用「整只眼（上睫毛线 + 眼白 + 高光 + 虹膜）在眼窗内整体平移」，
# 而不是把虹膜单独抠出来贴到擦成肤色的眼窝上：后者会丢掉眼白/睫毛/高光，108px 下看起来像肤色的两个点。
# 眼窗 = 底图实测非肤色眼区（L x106-118,y74-83；R x136-148,y72-80）外扩约 1.5px 羽化，不压到刘海/眉毛。
GAZE_EYE_WINDOWS = [
    # (cx, cy, rx, ry, feather)
    (112.6, 78.8, 9.2, 6.6, 2.4),
    (143.0, 76.0, 9.2, 6.2, 2.4),
]
# 眼白+高光（中性亮色）像素数下限：旧「擦眼窝贴虹膜」写法实测只有 L3/R2，整眼平移后 L5/R9 左右。
# 用独立写死的下限，防止再退回丢眼白的生成方式。
SCLERA_MIN = {"L": 4, "R": 4}
SCLERA_BOX_L = (104, 122, 71, 86)
SCLERA_BOX_R = (134, 152, 69, 84)

# ---- 像素守卫用的独立写死期望值（不从上面生成常量推导） ----
CORE_L = (108, 119, 74, 84)
CORE_R = (138, 147, 71, 80)
TRACK_L = (106, 120, 73, 85)
TRACK_R = (136, 149, 70, 82)


def int_grid():
    yy, xx = np.mgrid[0:CELL, 0:CELL].astype(np.float32)
    return xx, yy


def ellipse_weight(cx: float, cy: float, rx: float, ry: float, feather: float) -> np.ndarray:
    xx, yy = int_grid()
    d = np.sqrt(((xx - cx) / rx) ** 2 + ((yy - cy) / ry) ** 2)
    edge = (1.0 - d) * min(rx, ry)
    return np.clip(edge / max(feather, 0.5) + 0.5, 0.0, 1.0)


def bilinear_sample(arr: np.ndarray, sx: np.ndarray, sy: np.ndarray) -> np.ndarray:
    x0 = np.floor(sx).astype(int)
    y0 = np.floor(sy).astype(int)
    fx = (sx - x0)[..., None]
    fy = (sy - y0)[..., None]
    x0c, x1c = np.clip(x0, 0, CELL - 1), np.clip(x0 + 1, 0, CELL - 1)
    y0c, y1c = np.clip(y0, 0, CELL - 1), np.clip(y0 + 1, 0, CELL - 1)
    return (arr[y0c, x0c] * (1 - fx) * (1 - fy) + arr[y0c, x1c] * fx * (1 - fy)
            + arr[y1c, x0c] * (1 - fx) * fy + arr[y1c, x1c] * fx * fy)


def align_to_base(base_rgb: np.ndarray, target: Image.Image, box=(86, 108, 108, 148)) -> np.ndarray:
    """用口鼻区模板匹配把 target 平移对齐回 base（抵抗源帧 1~2px 的头部位移）。"""
    b = np.asarray(target.convert("RGBA")).astype(np.float32)
    x0, x1, y0, y1 = box
    best = None
    for dy in range(-4, 5):
        for dx in range(-4, 5):
            err = float(np.abs(base_rgb[y0:y1, x0:x1] - b[y0 + dy:y1 + dy, x0 + dx:x1 + dx, :3]).mean())
            if best is None or err < best[0]:
                best = (err, dx, dy)
    _, dx, dy = best
    out = np.roll(np.roll(b, -dy, axis=0), -dx, axis=1)
    return out[..., :3]


def opaque_layer(target_rgb: np.ndarray, mask: np.ndarray) -> Image.Image:
    arr = np.zeros((CELL, CELL, 4), dtype=np.float32)
    arr[..., :3] = target_rgb
    arr[..., 3] = np.round(np.clip(mask, 0.0, 1.0) * 255)
    return Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGBA")


def strip(cells: list[Image.Image]) -> Image.Image:
    sheet = Image.new("RGBA", (CELL * len(cells), CELL), (0, 0, 0, 0))
    for i, c in enumerate(cells):
        sheet.paste(c, (i * CELL, 0))
    return sheet


def build_cells() -> tuple[Image.Image, Image.Image]:
    base_im = Image.open(FRAMES_DIR / "idle-loop-01.png").convert("RGBA")
    closed_im = Image.open(FRAMES_DIR / "idle-loop-05.png").convert("RGBA")
    base_rgb = np.asarray(base_im).astype(np.float32)[..., :3]
    closed_rgb = align_to_base(base_rgb, closed_im)

    patch_mask = np.zeros((CELL, CELL), dtype=np.float32)
    for cx, _, _, _, py, prx, pry in IRIS_GEOMETRY:
        patch_mask = np.maximum(patch_mask, ellipse_weight(cx, py, prx, pry, 2.0))

    xx, yy = int_grid()
    # 眼神帧：整只眼（睫毛/眼白/高光/虹膜）在眼窗内按 dx 平移采样原画，
    # 而不是先擦掉眼窝再把虹膜精灵贴回去。保留原画结构，108px 下不再像「肤色上的两个点」。
    eye_window = np.zeros((CELL, CELL), dtype=np.float32)
    for cx, cy, rx, ry, feather in GAZE_EYE_WINDOWS:
        eye_window = np.maximum(eye_window, ellipse_weight(cx, cy, rx, ry, feather))

    def gaze_frame(dx: float) -> Image.Image:
        src = bilinear_sample(base_rgb, xx - dx, yy)
        rgb = base_rgb * (1 - eye_window[..., None]) + src * eye_window[..., None]
        return opaque_layer(rgb, patch_mask)

    open_cell = opaque_layer(base_rgb, patch_mask)
    half_cell = opaque_layer(bilinear_sample(closed_rgb, xx, yy + HALF_LIFT_PX), patch_mask)
    closed_cell = opaque_layer(closed_rgb, patch_mask)
    blink = strip([open_cell, half_cell, closed_cell, closed_cell.copy(), half_cell.copy(), open_cell.copy()])
    look = strip([open_cell, gaze_frame(GAZE_SHIFT_PX), gaze_frame(-GAZE_SHIFT_PX), open_cell.copy()])
    return blink, look


def composite(base: Image.Image, sheet: Image.Image, index: int) -> np.ndarray:
    cell = sheet.crop((index * 256, 0, (index + 1) * 256, 256))
    out = base.copy()
    out.alpha_composite(cell)
    return np.asarray(out).astype(np.float32)


def dark_stats(rgb: np.ndarray, box):
    """返回 (暗像素横坐标质心, 暗像素数, 最深 20 像素平均亮度 darkest20)。

    darkest20 衡量瞳孔实心度：被半透明层冲淡的鬼影瞳孔会变浅（旧素材 gaze2 左眼实测 97.2），实心虹膜约 60~72。
    """
    x0, x1, y0, y1 = box
    lum = rgb[y0:y1, x0:x1, :3].mean(axis=2)
    ys, xs = np.where(lum < 105)
    cx = float(xs.mean() + x0) if len(xs) else -1.0
    darkest20 = float(np.sort(lum.ravel())[:20].mean())
    return cx, int(len(xs)), darkest20


def min_core_alpha(sheet: Image.Image, index: int, box) -> int:
    x0, x1, y0, y1 = box
    cell = np.asarray(sheet.crop((index * 256, 0, (index + 1) * 256, 256)))
    return int(cell[y0:y1, x0:x1, 3].min())


def sclera_highlight_count(rgb: np.ndarray, box) -> int:
    """眼白 + 高光（中性亮色）像素数：用来守卫「眼神帧不能把眼白/高光盖成肤色」。"""
    x0, x1, y0, y1 = box
    sub = rgb[y0:y1, x0:x1, :3]
    lum = sub @ np.array([0.299, 0.587, 0.114], dtype=np.float32)
    chroma = sub[..., 0] - sub[..., 2]
    return int(((lum > 190) & (chroma < 52)).sum())


def check_eye_layers(layers_dir: Path = LAYERS_DIR, sync_check: bool | None = None) -> list[str]:
    """像素守卫：返回问题列表（空列表 = 通过）。"""
    if sync_check is None:
        sync_check = layers_dir.resolve() == LAYERS_DIR.resolve()
    problems: list[str] = []
    base = Image.open(layers_dir / "body-base.png").convert("RGBA")
    gaze = Image.open(layers_dir / "eyes-look.png").convert("RGBA")
    blink = Image.open(layers_dir / "eyes-blink.png").convert("RGBA")

    if sync_check:
        for name in ("body-base.png", "eyes-blink.png", "eyes-look.png"):
            a = np.asarray(Image.open(layers_dir / name).convert("RGBA")).astype(int)
            b = np.asarray(Image.open(APP_ASSETS_DIR / name).convert("RGBA")).astype(int)
            if a.shape != b.shape or int(np.abs(a - b).max()) != 0:
                problems.append(f"{name}: src/assets/pet 与 output/layers 不同步")

    # 1. 瞳孔核心必须完全不透明（alpha=255），杜绝底图瞳孔透出来形成重影
    for label, sheet, count in (("gaze", gaze, 4), ("blink", blink, 6)):
        for i in range(count):
            for eye, box in (("L", CORE_L), ("R", CORE_R)):
                alpha = min_core_alpha(sheet, i, box)
                if alpha != 255:
                    problems.append(f"{label} 第{i}格 {eye} 瞳孔核心最小 alpha={alpha}（应为 255）")

    # 2. 视线方向：1=向右看两眼同向右移，2=向左看两眼同向左移
    g0 = dark_stats(composite(base, gaze, 0), TRACK_L)
    r0 = dark_stats(composite(base, gaze, 0), TRACK_R)
    g1_l = dark_stats(composite(base, gaze, 1), TRACK_L)
    g1_r = dark_stats(composite(base, gaze, 1), TRACK_R)
    g2_l = dark_stats(composite(base, gaze, 2), TRACK_L)
    g2_r = dark_stats(composite(base, gaze, 2), TRACK_R)
    print(f"gaze 暗核：base L=({g0[0]:.2f},d20={g0[2]:.1f}) R=({r0[0]:.2f},d20={r0[2]:.1f})")
    print(f"gaze1(R)：L=({g1_l[0]:.2f},d20={g1_l[2]:.1f}) R=({g1_r[0]:.2f},d20={g1_r[2]:.1f})")
    print(f"gaze2(L)：L=({g2_l[0]:.2f},d20={g2_l[2]:.1f}) R=({g2_r[0]:.2f},d20={g2_r[2]:.1f})")

    if not (g1_l[0] - g0[0] >= 1.5 and g1_r[0] - r0[0] >= 1.5):
        problems.append(f"向右看位移不足或两眼不同向：L dx={g1_l[0] - g0[0]:.2f}, R dx={g1_r[0] - r0[0]:.2f}（均需 >=1.5）")
    if not (g2_l[0] - g0[0] <= -1.5 and g2_r[0] - r0[0] <= -1.5):
        problems.append(f"向左看位移不足或两眼不同向：L dx={g2_l[0] - g0[0]:.2f}, R dx={g2_r[0] - r0[0]:.2f}（均需 <=-1.5）")

    for label, l_st, r_st in (("向右看", g1_l, g1_r), ("向左看", g2_l, g2_r)):
        if l_st[2] > 80 or r_st[2] > 80:
            problems.append(f"{label} 瞳孔被冲淡/发虚：L d20={l_st[2]:.1f}, R d20={r_st[2]:.1f}（均需 <=80）")

    # 3. 闭眼帧必须真闭眼（合成后与未量化闭眼原片高度一致）
    f5 = np.asarray(Image.open(FRAMES_DIR / "idle-loop-05.png").convert("RGBA")).astype(np.float32)
    b2 = composite(base, blink, 2)
    for name, (x0, x1, y0, y1) in (("L", (105, 121, 73, 87)), ("R", (135, 150, 70, 83))):
        diff = float(np.abs(b2[y0:y1, x0:x1, :3] - f5[y0:y1, x0:x1, :3]).mean())
        if diff > 3.0:
            problems.append(f"闭眼帧 {name} 与闭眼原片偏差过大：mean diff={diff:.2f}（应 <=3.0）")

    # 4. 半闭眼左右对称（不能混入单眼 wink 帧）
    b1_l = dark_stats(composite(base, blink, 1), TRACK_L)
    b1_r = dark_stats(composite(base, blink, 1), TRACK_R)
    if abs(b1_l[1] - b1_r[1]) > 22:
        problems.append(f"半闭眼两眼不对称（疑似单眼 wink 帧）：L n={b1_l[1]} vs R n={b1_r[1]}")

    # 5. 眼神帧必须保留底图 Eye 区的眼白与高光：整眼平移会保留原画睫毛/眼白/高光，
    #    旧「擦眼窝贴虹膜」会盖掉它们（108px 下像肤色上的两个点）。阈值用 SCLERA_MIN 写死值。
    for i in (1, 2):
        rgb = composite(base, gaze, i)
        for eye, box in (("L", SCLERA_BOX_L), ("R", SCLERA_BOX_R)):
            n = sclera_highlight_count(rgb, box)
            if n < SCLERA_MIN[eye]:
                problems.append(
                    f"gaze 第{i}格 {eye} 眼白/高光被盖掉：余 {n} px（应 >= {SCLERA_MIN[eye]}）"
                )

    return problems


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="只跑像素守卫，不写文件")
    parser.add_argument("--layers-dir", type=Path, default=LAYERS_DIR, help="自定义图层目录（配 --check 用于对照验证）")
    args = parser.parse_args()

    if not args.check:
        blink, look = build_cells()
        blink.save(LAYERS_DIR / "eyes-blink.png", optimize=True)
        look.save(LAYERS_DIR / "eyes-look.png", optimize=True)
        # 同步到前端内联素材，body-base 保持原片不变
        for name in ("eyes-blink.png", "eyes-look.png"):
            (APP_ASSETS_DIR / name).write_bytes((LAYERS_DIR / name).read_bytes())
        print("已重建并同步 eyes-blink.png / eyes-look.png")

    problems = check_eye_layers(args.layers_dir.resolve())
    for p in problems:
        print("FAIL:", p)
    if problems:
        return 1
    print("eye layers ALL OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
