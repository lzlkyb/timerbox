from PIL import Image, ImageDraw, ImageFilter

src = r'D:/AItool/winapp/timerbox/docs/hezi/hezi-baby-walk-raw.png'
im = Image.open(src).convert('RGB')
W, H = im.size
FW = W // 4
print('size', W, H, 'frame width', FW)

BG = (211, 204, 199)


def bg_dist(c, bg):
    return ((c[0] - bg[0]) ** 2 + (c[1] - bg[1]) ** 2 + (c[2] - bg[2]) ** 2) ** 0.5


def halo(c):
    mx = max(c)
    return 190 <= mx <= 232 and (mx - min(c)) <= 22


def clean_frame(tile):
    w, h = tile.size
    orig = tile.load()
    # 每帧背景色略有差异：从四角取平均作为该帧背景参考色
    corners = [orig[3, 3], orig[w - 4, 3], orig[3, h - 4], orig[w - 4, h - 4]]
    bg_ref = tuple(sum(c[i] for c in corners) // 4 for i in range(3))

    work = tile.copy()
    MAG = (255, 0, 255)
    seeds = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)]
    for x in range(0, w, 32):
        seeds.append((x, 0)); seeds.append((x, h - 1))
    for y in range(0, h, 32):
        seeds.append((0, y)); seeds.append((w - 1, y))
    for seed in seeds:
        px = work.getpixel(seed)
        if abs(px[0] - bg_ref[0]) < 20 and abs(px[1] - bg_ref[1]) < 20 and abs(px[2] - bg_ref[2]) < 20:
            ImageDraw.floodfill(work, seed, MAG, thresh=22)
    wp = work.load()
    bg = bytearray(w * h)
    for y in range(h):
        for x in range(w):
            if wp[x, y] == MAG:
                bg[y * w + x] = 1

    # 光晕连通域：邻近背景（3px 膨胀内）的浅灰低色度像素块 -> 背景
    halo_px = bytearray(w * h)
    for y in range(h):
        for x in range(w):
            i = y * w + x
            if not bg[i] and halo(orig[x, y]):
                halo_px[i] = 1

    def dilate_bg(radius):
        pil = Image.new('L', (w, h), 0)
        p = pil.load()
        for y in range(h):
            for x in range(w):
                if bg[y * w + x]:
                    p[x, y] = 255
        return pil.filter(ImageFilter.MaxFilter(2 * radius + 1)).tobytes()

    for _ in range(4):
        near = dilate_bg(3)
        seen_h = bytearray(w * h)
        removed = 0
        for y in range(h):
            for x in range(w):
                i = y * w + x
                if not halo_px[i] or seen_h[i] or bg[i]:
                    continue
                comp = [(x, y)]
                seen_h[i] = 1
                k = 0
                touches = False
                while k < len(comp):
                    cx, cy = comp[k]; k += 1
                    if near[cy * w + cx] > 0:
                        touches = True
                    for dy in (-1, 0, 1):
                        for dx in (-1, 0, 1):
                            if dx == 0 and dy == 0:
                                continue
                            nx, ny = cx + dx, cy + dy
                            if not (0 <= nx < w and 0 <= ny < h):
                                continue
                            j = ny * w + nx
                            if not bg[j] and halo_px[j] and not seen_h[j]:
                                seen_h[j] = 1
                                comp.append((nx, ny))
                if touches:
                    for cx, cy in comp:
                        bg[cy * w + cx] = 1
                        halo_px[cy * w + cx] = 0
                    removed += len(comp)
        if not removed:
            break

    # 小碎块清理（<500px 视为噪声）
    seen = bytearray(w * h)
    for y in range(h):
        for x in range(w):
            i = y * w + x
            if bg[i] or seen[i]:
                continue
            comp = [(x, y)]
            seen[i] = 1
            k = 0
            while k < len(comp):
                cx, cy = comp[k]; k += 1
                for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)):
                    nx, ny = cx + dx, cy + dy
                    if 0 <= nx < w and 0 <= ny < h:
                        j = ny * w + nx
                        if not bg[j] and not seen[j]:
                            seen[j] = 1
                            comp.append((nx, ny))
            if len(comp) < 500:
                for cx, cy in comp:
                    bg[cy * w + cx] = 1

    TH = 34.0
    alpha = bytearray(w * h)
    for y in range(h):
        for x in range(w):
            i = y * w + x
            if bg[i]:
                alpha[i] = 0
                continue
            edge = False
            for dy in (-1, 0, 1):
                for dx in (-1, 0, 1):
                    nx, ny = x + dx, y + dy
                    if 0 <= nx < w and 0 <= ny < h and bg[ny * w + nx]:
                        edge = True
                        break
                if edge:
                    break
            if edge:
                d = bg_dist(orig[x, y], bg_ref)
                if d < TH:
                    a = max(0.0, min(1.0, (d - 5.0) / (TH - 5.0)))
                    alpha[i] = int(a * 255)
                else:
                    alpha[i] = 255
            else:
                alpha[i] = 255

    out = Image.new('RGBA', (w, h))
    op = out.load()
    for y in range(h):
        for x in range(w):
            r, g, b = orig[x, y]
            op[x, y] = (r, g, b, alpha[y * w + x])

    opaque = bytearray(w * h)
    for i in range(w * h):
        opaque[i] = 1 if alpha[i] >= 245 else 0
    for y in range(3, h - 3):
        for x in range(3, w - 3):
            a = alpha[y * w + x]
            if a == 0 or a >= 245:
                continue
            rs = gs = bs = n = 0
            for dy in range(-3, 4):
                for dx in range(-3, 4):
                    nx, ny = x + dx, y + dy
                    if opaque[ny * w + nx]:
                        r, g, b = orig[nx, ny]
                        rs += r; gs += g; bs += b; n += 1
            if n:
                op[x, y] = (rs // n, gs // n, bs // n, a)

    return out.crop(out.getbbox())


frames = []
for i in range(4):
    tile = im.crop((i * FW, 0, (i + 1) * FW, H))
    piece = clean_frame(tile)
    frames.append(piece)
    print('frame', i, 'piece', piece.size)

# 统一格子：最大宽/高 + 边距，底部基线对齐，水平居中
maxw = max(p.width for p in frames)
maxh = max(p.height for p in frames)
pad = 20
cell = max(maxw, maxh) + pad * 2
print('cell', cell, 'maxw', maxw, 'maxh', maxh)

sheet = Image.new('RGBA', (cell * 4, cell), (0, 0, 0, 0))
for i, piece in enumerate(frames):
    x = i * cell + (cell - piece.width) // 2
    y = cell - pad - piece.height
    sheet.paste(piece, (x, y), piece)

sheet.save(r'D:/AItool/winapp/timerbox/docs/hezi/hezi-baby-walk.png')
print('saved sheet', sheet.size)
