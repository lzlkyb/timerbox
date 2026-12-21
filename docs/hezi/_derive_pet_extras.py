"""从现有动作精灵图派生三组新业务动作素材（talk-loop / working-loop / notice-card）。

原稿没有随仓库提交、也没有这三组动作的拍摄原图，所以先由已有动作按同一套
256×256 横排规格重组派生：同一角色、同一脚底基线、同一透明背景，前端按
精灵图直接播放。专门的新原稿出图后覆盖同名文件即可，不需要改前端映射。

- talk-loop：listen 的说话节奏版，逐帧以脚底为锚做约 1px 的轻微起伏。
- working-loop：point-guide 里抬手操作/点按的几帧组成专注操作循环。
- notice-card：先抬头（listen 首帧），再抬手看向并指向任务卡。
"""

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent
OUT = ROOT.parent.parent / "src" / "assets" / "pet"
CELL = 256


def frames_of(name):
    sheet = Image.open(OUT / name).convert("RGBA")
    if sheet.height != CELL or sheet.width % CELL:
        raise SystemExit(f"{name}: 不是每格 {CELL} 的横排精灵图：{sheet.size}")
    count = sheet.width // CELL
    return [sheet.crop((index * CELL, 0, (index + 1) * CELL, CELL)) for index in range(count)]


def scale_about_feet(frame, factor, baseline=241):
    """以脚底基线为锚轻微缩放，脚不离开地面，只让头肩有细微起伏。"""
    if factor == 1.0:
        return frame
    width = max(1, int(round(CELL * factor)))
    height = max(1, int(round(CELL * factor)))
    scaled = frame.resize((width, height), Image.LANCZOS)
    canvas = Image.new("RGBA", (CELL, CELL), (0, 0, 0, 0))
    left = (CELL - width) // 2
    top = int(round(baseline - baseline * factor))
    canvas.alpha_composite(scaled, (left, top))
    return canvas


def write_sheet(name, frames):
    if not frames:
        raise SystemExit(f"{name}: 没有帧")
    sheet = Image.new("RGBA", (CELL * len(frames), CELL), (0, 0, 0, 0))
    for index, frame in enumerate(frames):
        sheet.alpha_composite(frame, (index * CELL, 0))
    sheet.save(OUT / name)
    print(f"saved {name}: {len(frames)} frames")


def main():
    listen = frames_of("listen.png")
    guide = frames_of("point-guide.png")

    # 说话循环：同一听姿的轻微节奏起伏，不改变站姿与脚底位置
    write_sheet(
        "talk-loop.png",
        [scale_about_feet(frame, factor) for frame, factor in zip(listen, [1.0, 1.006, 0.997, 1.006, 0.997, 1.0])],
    )

    # 执行任务：抬手在胸前专注操作、反复点按（取 point-guide 的 2–4 帧来回）
    write_sheet(
        "working-loop.png",
        [guide[index] for index in [2, 3, 4, 3, 2, 3]],
    )

    # 提示任务卡：先抬头看，再抬手指出任务卡
    write_sheet(
        "notice-card.png",
        [listen[0], guide[1], guide[2], guide[3], guide[4], guide[5]],
    )


if __name__ == "__main__":
    main()
