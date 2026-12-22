"""把角色素材量化为 256 色调色板 PNG，保留透明通道并压缩体积。

- 输入 / 输出：src/assets/pet/*.png（原地替换）。
- 每张图仍保持原来的像素尺寸、横排帧数与脚底基线，前端不用改播放逻辑。
- 256 色调色板足以容纳同一角色的肤色、粉衣、棕发与柔和描边，体积约降到原来的 15–20%。
- 运行后请打开 src/agent 相关预览或设计稿抽查边缘、发丝和脸部是否出现色块。
"""

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent
ASSETS = ROOT.parent.parent / "src" / "assets" / "pet"
COLORS = 256


def quantize(path: Path) -> tuple[int, int, int, int]:
    before = path.stat().st_size
    original = Image.open(path).convert("RGBA")
    size = original.size
    palette = original.quantize(
        colors=COLORS,
        method=Image.Quantize.FASTOCTREE,
        dither=Image.Dither.FLOYDSTEINBERG,
    )
    palette.save(path, optimize=True)
    after = path.stat().st_size
    # 读回来验证：尺寸不变、透明角仍在、帧数不变
    check = Image.open(path).convert("RGBA")
    if check.size != size:
        raise SystemExit(f"{path.name}: 量化后尺寸变了 {size} → {check.size}")
    corners = [check.getpixel((0, 0))[3], check.getpixel((size[0] - 1, size[1] - 1))[3]]
    if any(corners):
        raise SystemExit(f"{path.name}: 量化后四角不再透明 {corners}")
    frames = size[0] // 256 if size[1] == 256 else 1
    return before, after, frames, size


def main():
    total_before = 0
    total_after = 0
    for path in sorted(ASSETS.glob("*.png")):
        # avatar.png 是 144×144 的头像小图，早已是调色板 PNG；重新量化只会白白掉画质
        if path.name == "avatar.png":
            print(f"{path.name:18s} 跳过（头像小图，保持原样）")
            continue
        before, after, frames, size = quantize(path)
        total_before += before
        total_after += after
        print(
            f"{path.name:18s} {size[0]}x{size[1]} {frames} 帧  {before / 1024:6.1f} KB → {after / 1024:5.1f} KB"
            f"（{100 * (1 - after / before):4.1f}% 更小）"
        )
    saved = 100 * (1 - total_after / total_before)
    print(
        f"合计 {total_before / 1024:.1f} KB → {total_after / 1024:.1f} KB，省 {saved:.1f}%"
    )


if __name__ == "__main__":
    main()
