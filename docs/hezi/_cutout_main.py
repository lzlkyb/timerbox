from PIL import Image, ImageDraw, ImageFilter

src = r'D:/AItool/winapp/timerbox/docs/hezi/hezi-baby-raw.png'
im = Image.open(src).convert('RGB')
w, h = im.size
print('size', w, h)

# 原稿背景是均匀浅灰 (~219,215,211)。角色和背景色差小的地方是奶白衣物，
# 所以只用「从边界 flood fill」来定背景，不做全局颜色删除。
BG = (219, 215, 211)


def bg_dist(c):
    return ((c[0] - BG[0]) ** 2 + (c[1] - BG[1]) ** 2 + (c[2] - BG[2]) ** 2) ** 0.5


work = im.copy()
MAG = (255, 0, 255)
seeds = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)]
for x in range(0, w, 48):
    seeds.append((x, 0)); seeds.append((x, h - 1))
for y in range(0, h, 48):
    seeds.append((0, y)); seeds.append((w - 1, y))
for seed in seeds:
    px = work.getpixel(seed)
    if abs(px[0] - BG[0]) < 18 and abs(px[1] - BG[1]) < 18 and abs(px[2] - BG[2]) < 18:
        ImageDraw.floodfill(work, seed, MAG, thresh=20)

pix = work.load()
orig = im.load()
bg = bytearray(w * h)
for y in range(h):
    for x in range(w):
        if pix[x, y] == MAG:
            bg[y * w + x] = 1

# 角落有几颗背景色差略大的像素没被 floodfill 吃掉（贴边孤立碎点），
# 按连通域删掉所有小碎块（< 600px），保留角色主体。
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
        if len(comp) < 600:
            for cx, cy in comp:
                bg[cy * w + cx] = 1

# 头发外圈自带一圈浅灰描边（lum 190-232、低色度 <=22）。奶白衣物 lum >= 241，
# 不会落进这个范围，所以按「邻近背景的光晕连通域 = 背景」来清。
def halo(c):
    mx = max(c)
    return 190 <= mx <= 232 and (mx - min(c)) <= 22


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

# 边缘过渡带：紧贴背景的像素如果颜色介于背景和角色之间（与背景距离 < 34），
# 用来做半透明羽化，而不是硬切
TH = 34.0
alpha = bytearray(w * h)
for y in range(h):
    for x in range(w):
        i = y * w + x
        if bg[i]:
            alpha[i] = 0
            continue
        # 离背景 1-2px 内的像素做软 alpha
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
            d = bg_dist(orig[x, y])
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

# 边缘去污：半透明像素的 RGB 用邻近不透明像素平均色替换（防灰边）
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

out.save(r'D:/AItool/winapp/timerbox/docs/hezi/hezi-baby-2048.png')
hist = out.getchannel('A').histogram()
print('transparent:', hist[0], 'opaque:', hist[255], 'bbox:', out.getbbox())
