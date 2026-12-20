"""Draws the scenery and item pictures of the Blocks theme, pixel by pixel. Run it after a change:
python3 apps/web/scripts/draw-looks.py"""
import math, random, struct, zlib
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "public/looks"
rgb = lambda h: tuple(int(h[i:i + 2], 16) for i in (0, 2, 4))

def save(name, rows):
    """rows of (r,g,b) or (r,g,b,a)"""
    raw = b"".join(b"\0" + bytes(v for p in row for v in (p + (255,))[:4]) for row in rows)
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    (OUT / name).write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", len(rows[0]), len(rows), 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))

def tex(colors, weights, seed):
    roll = random.Random(seed)
    return [[rgb(roll.choices(colors, weights)[0]) for _ in range(16)] for _ in range(16)]
dirt = tex(["866043", "79553a", "966c4a", "593d29", "b9855c"], [40, 25, 20, 10, 5], 1)
stone = tex(["7f7f7f", "747474", "8c8c8c", "686868"], [45, 25, 20, 10], 2)
green = tex(["5d9c3c", "6cb045", "4f8a32", "7cc052"], [40, 25, 20, 15], 3)
leaf = tex(["2f6b1f", "3c7f28", "265819", "4a9433"], [35, 30, 25, 10], 4)
sand = tex(["dbd3a0", "d1c88f", "e6dfb0"], [50, 30, 20], 5)
water = tex(["3f76e4", "3a6dd6", "4b82ee"], [60, 25, 15], 6)
roll = random.Random(7)
grass = [row[:] for row in dirt]
for x in range(16):
    for y in range(3 + roll.randrange(0, 3)): grass[y][x] = green[y][x]
log = [[rgb(("6b5232", "57411f", "7a6040", "4a3719")[(x * 7 // 5 + (y // 5) * (x % 3)) % 4]) for x in range(16)] for y in range(16)]
ore = lambda color, seed: [[rgb(color) if random.Random(seed * 999 + (x // 2) * 31 + (y // 2) * 17).random() > .84 and 1 < x < 14 and 1 < y < 14 else stone[y][x] for x in range(16)] for y in range(16)]
ores = [ore("2b2b2b", 1), ore("e0b890", 2), ore("5decf5", 5), ore("ff3030", 9)]

W, H = 40, 22
def noise(x, seed, scale):
    at = x / scale; i = math.floor(at); f = at - i; f = f * f * (3 - 2 * f)
    v = lambda n: random.Random(n * 7919 + seed).random()
    return v(i) * (1 - f) + v(i + 1) * f

def scene():
    # Sky in flat steps, as a low sun leaves it.
    sky = [rgb(c) for c in ("5a86d8", "6690dc", "7299e0", "7fa4e4", "8db0e8", "9cbcec", "adc9ef", "bfd5f1", "d2e0f0", "e6e6e4", "f3e3cd", "f8dcb8")]
    px = [[sky[min(len(sky) - 1, y // 18)] for _ in range(W * 16)] for y in range(H * 16)]
    def rect(x, y, w, h, color, mix=1.0):
        for yy in range(max(0, y), min(H * 16, y + h)):
            for xx in range(max(0, x), min(W * 16, x + w)):
                px[yy][xx] = tuple(round(a * (1 - mix) + b * mix) for a, b in zip(px[yy][xx], color))
    rect(500, 40, 36, 36, rgb("fff6c8")); rect(504, 44, 28, 28, rgb("fffdf0"))
    for cx, cy, parts in [(40, 30, [(0, 8, 96, 12), (24, 0, 48, 8)]), (210, 52, [(0, 8, 72, 8), (12, 0, 36, 8), (30, 16, 60, 8)]), (360, 22, [(0, 8, 84, 12), (36, 0, 36, 8)]), (560, 92, [(0, 0, 70, 8), (16, 8, 60, 8)]), (110, 104, [(0, 0, 60, 8), (20, 8, 64, 8)])]:
        for x, y, w, h in parts: rect(cx + x, cy + y, w, h, (255, 255, 255), .82)
    # Three ridges, each nearer and darker.
    for seed, base, span, scale, color in [(11, 9.2, 5, 7, "a9c3dc"), (23, 11, 4.5, 6, "7fa6b0"), (31, 12.6, 4, 5, "5c8f76")]:
        for x in range(W * 2):
            top = int((base - noise(x / 2, seed, scale) * span) * 2) * 8 + 24
            rect(x * 8, top, 8, H * 16, rgb(color)); rect(x * 8, top, 8, 4, tuple(min(255, c + 14) for c in rgb(color)))
    def put(x, y, t, shade=1.0):
        for yy in range(16):
            for xx in range(16):
                if 0 <= y * 16 + yy < H * 16 and 0 <= x * 16 + xx < W * 16: px[y * 16 + yy][x * 16 + xx] = tuple(min(255, round(c * shade)) for c in t[yy][xx])
    ground = [13 + round(noise(x, 5, 6) * 4.4 - 1.2) for x in range(W)]
    lake = range(15, 23); level = 16
    for x in lake: ground[x] = 17
    ground[14] = ground[23] = 16; ground[13] = min(ground[13], 15); ground[24] = min(ground[24], 15)
    for x in range(W):
        for y in range(ground[x], H):
            depth = y - ground[x]
            wet = x in lake or x in (14, 23)
            t = (sand if wet else grass) if depth == 0 else (sand if wet else dirt) if depth < 3 else stone
            if t is stone and random.Random(x * 91 + y * 7).random() > .84: t = ores[(x * 5 + y * 3) % 4]
            put(x, y, t, max(.55, 1 - depth * .07))
    for x in lake:
        for yy in range(level * 16 + 3, 17 * 16): 
            for xx in range(16): px[yy][x * 16 + xx] = tuple(round(a * .25 + b * .75) for a, b in zip(px[yy][x * 16 + xx], water[yy % 16][xx]))
        rect(x * 16, level * 16 + 3, 16, 1, (190, 215, 255), .7)
    for x, tall in [(3, 4), (8, 5), (28, 5), (33, 4), (37, 6)]:
        base = ground[x]
        for dy in range(tall, tall + 4):
            wide = 2 if dy < tall + 2 else 1
            for dx in range(-wide, wide + 1):
                if dy == tall + 3 and abs(dx) == 1 and (x + dx) % 2: continue
                put(x + dx, base - dy + 1, leaf, 1.12 if dy == tall + 3 else .95 if dx < 0 else .85)
        for dy in range(1, tall): put(x, base - dy, log)
    flowers = random.Random(3)
    for x in range(W):
        if x in lake or x in (13, 14, 23, 24, 3, 8, 28, 33, 37): continue
        top = ground[x] * 16
        for _ in range(3):
            fx = x * 16 + flowers.randrange(1, 14); tall = flowers.randrange(3, 8)
            rect(fx, top - tall, 1, tall, rgb("4f8a32"))
            if flowers.random() > .78: rect(fx - 1, top - tall - 2, 3, 3, rgb(flowers.choice(["e8443a", "ffd83d", "ffffff"])))
    return px
save("blocks.png", scene())

# Things to hold: sixteen by sixteen, on nothing.
P = {".": (0, 0, 0, 0), "k": rgb("1b1511"), "b": rgb("8a5a2b"), "B": rgb("a9743a"), "d": rgb("5d3a19"), "g": rgb("9a9a9a"), "G": rgb("d8d8d8"), "D": rgb("565656"), "r": rgb("e0352b"), "w": rgb("ffffff"),
     "n": rgb("3b2415"), "N": rgb("54341f"), "c": rgb("41d9d0"), "C": rgb("a8fff6"), "y": rgb("f7d23e"), "o": rgb("d6902a"), "p": rgb("b455e0"), "P": rgb("e3a6ff"), "R": rgb("8f1d18"), "e": rgb("54c43b")}
def item(name, art):
    rows = [line.ljust(16, ".")[:16] for line in art.strip("\n").split("\n")]
    rows += ["." * 16] * (16 - len(rows)); save(f"item-{name}.png", [[P[c] for c in row] for row in rows])

def cube(name, top, side):
    """The block as it looks in the hand: a top and two sides."""
    S = 32; px = [[(0, 0, 0, 0)] * S for _ in range(S)]
    for y in range(S):
        for x in range(S):
            u, v = (x + .5 - 16) / 14, (y + .5 - 9) / 7
            a, b = (u + v + 1) / 2, (v - u + 1) / 2
            if 0 <= a < 1 and 0 <= b < 1: px[y][x] = top[int(b * 16)][int(a * 16)]; continue
            if abs(u) < 1:
                edge = 9 + 7 * (1 - abs(u)); down = (y + .5 - edge) / 15
                if 0 <= down < 1:
                    across = u + 1 if u < 0 else u
                    shade = .8 if u < 0 else .62
                    px[y][x] = tuple(round(c * shade) for c in side[int(down * 16)][min(15, int(across * 16))])
    save(f"item-{name}.png", px)
cube("home", green, grass)
plank = [[rgb("6f4a26") if y % 5 == 4 or (x + (y // 5) * 6) % 13 == 0 else rgb(("9a6b3b", "8f6235", "a57443")[(x * 3 + y * 5) % 3]) for x in range(16)] for y in range(16)]
dark = [[tuple(round(c * .55) for c in p) for p in row] for row in plank]
juke = [[rgb("111111") if 6 < y < 9 and 3 < x < 12 else dark[y][x] for x in range(16)] for y in range(16)]
cube("mix", juke, dark)
chest = [[rgb("2c1b0c") if y in (0, 15) or x in (0, 15) or y == 5 else rgb("d8d8d8") if 3 < y < 8 and 6 < x < 9 else plank[y][x] for x in range(16)] for y in range(16)]
cube("library", [[rgb("2c1b0c") if x in (0, 15) or y in (0, 15) else plank[y][x] for x in range(16)] for y in range(16)], chest)
item("search", """
.....kkkkk
...kkgGGGgkk
..kgGwDDDDGgk
..kGDDDDrDDGk
.kgDDDDrrDDDgk
.kGDDDrrrDDDGk
.kGDDDkrrDDDGk
.kGDDGkkDDDDGk
.kgDDGGkDDDDgk
..kGDGDDDDDGk
..kgGDDDDDGgk
...kkgGGGgkk
.....kkkkk
""")
item("admin", """
......kk
.....kPPk
....kPCCPk
....kpPPpk
..kkkkppkkkk
.kccckkkkccck
.kcCccccccCck
..kcCCccccck
...kccccccck
....kcccck
....kcccck
.....kcck
......kk
""")
item("settings", """
...........kkk
..........kCck
.........kCcck
........kCcck
.......kCcck
......kCcck
..kk.kCcck
..kckCcck
...kccck
...kccck
..kNkkcck
.kNk..kkk
kNk
kk
""")
print("drawn")
