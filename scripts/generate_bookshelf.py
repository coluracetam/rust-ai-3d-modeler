"""Generate a detailed walnut bookcase, its books and decor as vertex-colored OBJ parts.

Output: assets/generated/bookshelf/ in metres, floor at y=0, centred on x=0, front facing +z.

  bookshelf_walnut.obj    carcass, plinth + bun feet, base/waist/crown mouldings, dentils,
                          fluted pilasters, arched frieze with rosettes, panelled sides,
                          tongue-and-groove back, shelves with lipped edges, panelled doors
  bookshelf_books.obj     ~100 cloth and leather books: covers, page blocks, rounded spines,
                          raised hubs, gilt title panels and bands, leaning books and stacks
  bookshelf_brass.obj     door knobs, keyhole escutcheon, hinge barrels, bookend
  bookshelf_ceramic.obj   cobalt vase, ginger jar with lid, glazed bowl
"""
import json
import math
import random
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from meshkit import (Mesh, Xform, add, box, clamp, lathe, lerp, molding_run, mul, petals,  # noqa: E402
                     profile, raised_panel, smoothstep, tube)

R = random.Random(20261110)
OUT = Path(__file__).resolve().parents[1] / 'assets/generated/bookshelf'

wood = Mesh('Walnut bookcase'); books = Mesh('Books'); brass = Mesh('Brass hardware'); ceramic = Mesh('Ceramics')

WALNUT = (0.40, 0.225, 0.115)
BRASS = (0.86, 0.66, 0.32)

# ----------------------------------------------------------------------------- dimensions
HW = 0.50                    # half outer width of the carcass
BACK, FRONT, FF = -0.18, 0.18, 0.20     # back face, carcass front, face-frame front
STILE_IN = 0.44              # face-frame stiles cover |x| 0.44 .. 0.50
INNER = 0.475                # inside face of the side panels
PLINTH_TOP = 0.115
WAIST_Y0, WAIST_Y1 = 0.775, 0.805
SHELVES = [1.09, 1.35, 1.59]            # shelf centre heights
SHELF_T = 0.024
FRIEZE_Y0, CASE_TOP = 1.76, 1.86
CROWN_H = 0.095


def valance_bottom(x):
    return FRIEZE_Y0 - 0.04 * (min(abs(x), STILE_IN) / STILE_IN) ** 2.2


def tone(shade=1.0, interior=False):
    k = R.uniform(0.9, 1.08) * shade
    warm = R.uniform(-0.02, 0.02)
    base = (WALNUT[0] * k + warm, WALNUT[1] * k, WALNUT[2] * k - warm * 0.5)
    phase = R.uniform(0, 100)

    def color(p, *_):
        streak = 1 + 0.06 * math.sin(p[1] * 31 + p[0] * 13 + phase) + 0.035 * math.sin(p[2] * 87 + phase * 2)
        depth = 0.62 + 0.38 * smoothstep(BACK, FRONT, p[2]) if interior else 1.0
        return mul(base, streak * depth)
    return color


# ============================================================================= CARCASS
# bun feet
BUN = profile([(0.0, 0.026), (0.006, 0.033), (0.020, 0.038), (0.034, 0.033), (0.040, 0.028, 'sharp'),
               (0.041, 0.022), (0.046, 0.022)], 4)
for x in (-0.45, 0.45):
    for z in (-0.13, 0.15):
        lathe(wood, (x, 0, z), (0, 1, 0), BUN, 28, tone(), label='bun foot')

box(wood, (-HW - 0.015, 0.045, BACK - 0.005), (HW + 0.015, PLINTH_TOP, FF + 0.015), tone(), 'plinth')


def ogee(a0, a1, b0, b1, n=8):
    pts = []
    for i in range(n + 1):
        t = i / n; s = (1 - math.cos(math.pi * t)) / 2
        pts.append((lerp(a0, a1, s), lerp(b0, b1, t)))
    return pts


def arc(ca, cb, r, t0, t1, n=8):
    return [(ca + r * math.cos(math.radians(lerp(t0, t1, i / n))), cb + r * math.sin(math.radians(lerp(t0, t1, i / n))))
            for i in range(n + 1)]


# profiles are CCW loops in (a = outward from the case face, b = along `up`)
BASE_PROFILE = [(0, 0), (0.016, 0), (0.016, 0.004)] + ogee(0.016, 0.004, 0.006, 0.026)[1:] + [(0.004, 0.032), (0, 0.032)]
QUARTER_ROUND = [(0, 0), (0.013, 0)] + arc(0, 0, 0.013, 0, 90, 10)[1:-1] + [(0, 0.013)]
CROWN_PROFILE = ([(0, 0), (0.014, 0), (0.014, 0.006)] + arc(0.040, 0.006, 0.026, 180, 90, 10)[1:]
                 + [(0.044, 0.032), (0.044, 0.038)] + ogee(0.044, 0.074, 0.038, 0.080, 10)[1:]
                 + [(0.078, 0.080), (0.078, CROWN_H), (0, CROWN_H)])
CAPITAL_PROFILE = [(0, 0), (0.006, 0), (0.006, 0.004)] + arc(0.006, 0.010, 0.006, -90, 90, 6)[1:] + [(0.004, 0.022), (0.004, 0.028), (0, 0.028)]


def case_moulding(prof, y, color, up=(0, 1, 0), face_z=FF, half=HW, back_z=BACK):
    """Front run plus two side returns, mitred at the front corners."""
    molding_run(wood, prof, (-half, y, face_z), (half, y, face_z), (0, 0, 1), up, color)
    for sx in (-1, 1):
        molding_run(wood, prof, (sx * half, y, back_z), (sx * half, y, face_z), (sx, 0, 0), up, color,
                    miter_start=False, miter_end=True)


case_moulding(BASE_PROFILE, PLINTH_TOP, tone(), face_z=FF + 0.015, half=HW + 0.015, back_z=BACK - 0.005)

# side panels with raised fields on their outer faces
for sx in (-1, 1):
    box(wood, (min(sx * INNER, sx * HW), PLINTH_TOP, BACK), (max(sx * INNER, sx * HW), CASE_TOP, FRONT), tone(),
        'side')
    for yc, h in ((0.455, 0.56), (1.32, 0.98)):
        raised_panel(wood, (sx * HW, yc, 0.01), (0, 0, 1), (0, 1, 0), (sx, 0, 0), 0.27, h, 0.032, 0.008, tone(0.97),
                     'side field')

# tongue-and-groove back: dark backing with individual planks in the open section
box(wood, (-INNER, PLINTH_TOP, BACK), (INNER, CASE_TOP, BACK + 0.008), lambda p: (0.10, 0.055, 0.03), 'backing')
n_planks = 10
pw = 2 * INNER / n_planks
for i in range(n_planks):
    x0 = -INNER + i * pw + 0.002
    box(wood, (x0, WAIST_Y1, BACK + 0.008), (x0 + pw - 0.004, CASE_TOP, BACK + 0.019), tone(0.92, True), 'plank')
    # V-groove chamfer strips either side of each plank
    for xe in (x0, x0 + pw - 0.004):
        box(wood, (xe - 0.0012, WAIST_Y1, BACK + 0.008), (xe + 0.0012, CASE_TOP, BACK + 0.016),
            lambda p: (0.08, 0.045, 0.025), 'groove')

# face frame
for sx in (-1, 1):
    box(wood, (min(sx * STILE_IN, sx * HW), PLINTH_TOP, FRONT), (max(sx * STILE_IN, sx * HW), CASE_TOP, FF), tone(),
        'stile')
box(wood, (-STILE_IN, PLINTH_TOP, FRONT), (STILE_IN, 0.17, FF), tone(), 'bottom rail')
box(wood, (-STILE_IN, 0.745, FRONT), (STILE_IN, WAIST_Y0, FF), tone(), 'cabinet top rail')

# waist: cabinet top board with a quarter-round beneath its edge
box(wood, (-HW - 0.012, WAIST_Y0, BACK), (HW + 0.012, WAIST_Y1, FF + 0.018), tone(), 'waist board')
case_moulding(QUARTER_ROUND, WAIST_Y0, tone(), up=(0, -1, 0))

# shelves with lipped front edges
for yc in SHELVES:
    box(wood, (-INNER, yc - SHELF_T / 2, BACK + 0.019), (INNER, yc + SHELF_T / 2, FRONT - 0.004), tone(1.0, True),
        'shelf')
    box(wood, (-STILE_IN, yc - SHELF_T / 2 - 0.004, FRONT - 0.004), (STILE_IN, yc + SHELF_T / 2, FRONT + 0.010),
        tone(1.05), 'shelf lip')
    tube(wood, [(-STILE_IN, yc - SHELF_T / 2 - 0.002, FRONT + 0.010), (STILE_IN, yc - SHELF_T / 2 - 0.002, FRONT + 0.010)],
         0.0045, 12, mul(WALNUT, 1.02), 'shelf bead')
# hidden shelf under the open section
box(wood, (-INNER, WAIST_Y1 - 0.02, BACK + 0.008), (INNER, WAIST_Y1, FRONT), tone(1.0, True), 'case floor')

# fluted pilasters on the upper stiles, with plinth blocks and moulded capitals
for sx in (-1, 1):
    xa, xb = sorted((sx * (STILE_IN - 0.003), sx * (HW + 0.003)))
    box(wood, (xa, WAIST_Y1, FF), (xb, 0.85, FF + 0.012), tone(), 'pilaster base')
    box(wood, (xa, 0.85, FF), (xb, 1.715, FF + 0.006), tone(), 'pilaster shaft')
    molding_run(wood, CAPITAL_PROFILE, (xa, 1.715, FF + 0.006), (xb, 1.715, FF + 0.006), (0, 0, 1), (0, 1, 0),
                tone(), miter_start=False, miter_end=False, label='capital')
    for k in range(3):
        x = lerp(xa, xb, (k + 1) / 4)
        tube(wood, [(x, lerp(0.875, 1.69, i / 24), FF + 0.0062) for i in range(25)],
             lambda t: 0.0045 * min(1.0, 6 * min(t, 1 - t)) ** 0.5 + 0.0006, 10,
             mul(WALNUT, 0.55), 'flute')

# frieze with an arched valance, corner blocks and rosettes
box(wood, (-STILE_IN, FRIEZE_Y0, FRONT), (STILE_IN, CASE_TOP, FF), tone(), 'frieze')
xs = [lerp(-STILE_IN, STILE_IN, i / 60) for i in range(61)]
wood.piece('valance')
vc = tone(0.98)
zf, zb = FF - 0.002, FRONT + 0.002
front = [(wood.v((x, FRIEZE_Y0, zf), vc((x, FRIEZE_Y0, zf))), wood.v((x, valance_bottom(x), zf), vc((x, 1.7, zf)))) for x in xs]
back = [(wood.v((x, FRIEZE_Y0, zb), vc((x, FRIEZE_Y0, zb))), wood.v((x, valance_bottom(x), zb), vc((x, 1.7, zb)))) for x in xs]
for i in range(60):
    (ft0, fb0), (ft1, fb1) = front[i], front[i + 1]
    (bt0, bb0), (bt1, bb1) = back[i], back[i + 1]
    wood.face(fb0, fb1, ft1, ft0)          # front (+z)
    wood.face(bb1, bb0, bt0, bt1)          # back
    wood.face(fb0, bb0, bb1, fb1)          # curved underside
    wood.face(ft1, bt1, bt0, ft0)          # top
wood.face(front[0][1], front[0][0], back[0][0], back[0][1])
wood.face(front[-1][0], front[-1][1], back[-1][1], back[-1][0])
wood.end_piece()

ROSETTE = profile([(0.0, 0.030), (0.002, 0.029), (0.005, 0.025), (0.008, 0.016, 'sharp'), (0.0082, 0.012),
                   (0.012, 0.009), (0.0145, 0.005), (0.0155, 0.0008)], 3)
lathe(wood, (0, 1.81, FF - 0.001), (0, 0, 1), ROSETTE, 72, lambda p, *_: mul(WALNUT, 0.85), petals(12, 0.24), 'rosette')
for sx in (-1, 1):
    xa, xb = sorted((sx * (STILE_IN - 0.004), sx * (HW + 0.004)))
    box(wood, (xa, 1.766, FF), (xb, 1.832, FF + 0.010), tone(), 'corner block')
    lathe(wood, (sx * (STILE_IN + HW) / 2, 1.799, FF + 0.0095), (0, 0, 1),
          profile([(0, 0.019), (0.002, 0.018), (0.004, 0.015), (0.006, 0.009, 'sharp'), (0.0062, 0.007),
                   (0.009, 0.005), (0.0105, 0.0006)], 3), 48, lambda p, *_: mul(WALNUT, 0.85), petals(8, 0.28),
          'corner rosette')

# dentil course under the crown
y0, y1 = CASE_TOP - 0.026, CASE_TOP
x = -HW + 0.004
while x + 0.012 <= HW:
    box(wood, (x, y0, FF), (x + 0.012, y1, FF + 0.012), tone(1.03), 'dentil'); x += 0.022
for sx in (-1, 1):
    z = FF - 0.016
    while z - 0.012 >= BACK + 0.01:
        xa, xb = sorted((sx * HW, sx * (HW + 0.012)))
        box(wood, (xa, y0, z - 0.012), (xb, y1, z), tone(1.03), 'dentil'); z -= 0.022

# crown and top
box(wood, (-HW, CASE_TOP - 0.002, BACK), (HW, CASE_TOP + 0.022, FF), tone(), 'top board')
case_moulding(CROWN_PROFILE, CASE_TOP, tone())
box(wood, (-HW - 0.082, CASE_TOP + CROWN_H, BACK), (HW + 0.082, CASE_TOP + CROWN_H + 0.018, FF + 0.082), tone(),
    'cap board')

# ============================================================================= DOORS
DOOR_Y0, DOOR_Y1 = 0.176, 0.740
for sx in (-1, 1):
    xa, xb = sorted((sx * 0.003, sx * (STILE_IN - 0.003)))
    z0, z1 = FF, FF + 0.022
    sw, rw = 0.06, 0.07
    box(wood, (xa, DOOR_Y0, z0), (xa + sw, DOOR_Y1, z1), tone(), 'door stile')
    box(wood, (xb - sw, DOOR_Y0, z0), (xb, DOOR_Y1, z1), tone(), 'door stile')
    box(wood, (xa + sw, DOOR_Y0, z0), (xb - sw, DOOR_Y0 + rw, z1), tone(), 'door rail')
    box(wood, (xa + sw, DOOR_Y1 - rw, z0), (xb - sw, DOOR_Y1, z1), tone(), 'door rail')
    box(wood, (xa + sw - 0.004, DOOR_Y0 + rw - 0.004, z0), (xb - sw + 0.004, DOOR_Y1 - rw + 0.004, z0 + 0.010),
        tone(0.9), 'door panel back')
    pw_ = (xb - xa) - 2 * sw + 0.004; ph = (DOOR_Y1 - DOOR_Y0) - 2 * rw + 0.004
    raised_panel(wood, ((xa + xb) / 2, (DOOR_Y0 + DOOR_Y1) / 2, z0 + 0.010), (1, 0, 0), (0, 1, 0), (0, 0, 1),
                 pw_, ph, 0.035, 0.010, tone(), 'door field')
    # sticking bead around the panel opening
    for (p0, p1) in (((xa + sw, DOOR_Y0 + rw), (xb - sw, DOOR_Y0 + rw)), ((xa + sw, DOOR_Y1 - rw), (xb - sw, DOOR_Y1 - rw)),
                     ((xa + sw, DOOR_Y0 + rw), (xa + sw, DOOR_Y1 - rw)), ((xb - sw, DOOR_Y0 + rw), (xb - sw, DOOR_Y1 - rw))):
        tube(wood, [(p0[0], p0[1], z1), (p1[0], p1[1], z1)], 0.0032, 10, mul(WALNUT, 0.95), 'door bead')

    # brass: knob near the meeting stiles, hinge barrels on the outer edge
    kx = sx * 0.033
    lathe(brass, (kx, 0.475, z1), (0, 0, 1),
          profile([(0, 0.010), (0.003, 0.0085), (0.006, 0.0055, 'sharp'), (0.012, 0.0050), (0.018, 0.0095),
                   (0.025, 0.0135), (0.031, 0.0110), (0.0345, 0.0050), (0.0355, 0.0008)], 4), 28, BRASS, label='knob')
    for hy in (0.25, 0.665):
        hx = sx * (STILE_IN - 0.002)
        lathe(brass, (hx, hy - 0.03, z1 - 0.004), (0, 1, 0),
              profile([(0, 0.0005), (0.003, 0.004), (0.006, 0.0055, 'sharp'), (0.054, 0.0055, 'sharp'),
                       (0.057, 0.004), (0.060, 0.0005)], 3), 16, BRASS, label='hinge')
# escutcheon on the right door
lathe(brass, (0.033, 0.43, FF + 0.022), (0, 0, 1),
      profile([(0, 0.011), (0.0008, 0.0105), (0.0016, 0.0085), (0.0021, 0.004), (0.0022, 0.0005)], 2), 40, BRASS,
      petals(6, 0.18), 'escutcheon')
box(brass, (0.0315, 0.426, FF + 0.0236), (0.0345, 0.434, FF + 0.0244), (0.05, 0.04, 0.03), 'keyhole')
lathe(brass, (0.033, 0.4355, FF + 0.0236), (0, 0, 1), [(0, 0.0026), (0.0009, 0.0026), (0.001, 0.0005)], 16,
      (0.05, 0.04, 0.03), label='keyhole top')


# ============================================================================= BOOKS
CLOTH = [(0.42, 0.08, 0.07), (0.10, 0.16, 0.32), (0.11, 0.26, 0.17), (0.55, 0.42, 0.24), (0.07, 0.07, 0.08),
         (0.62, 0.48, 0.16), (0.82, 0.78, 0.66), (0.30, 0.14, 0.24), (0.20, 0.34, 0.38), (0.58, 0.24, 0.12)]
LEATHER = [(0.33, 0.14, 0.06), (0.24, 0.10, 0.06), (0.45, 0.22, 0.09), (0.18, 0.08, 0.05), (0.38, 0.06, 0.05)]
GOLD = (0.80, 0.62, 0.26)
PAGES = (0.93, 0.89, 0.78)


def orient_convex(m, f0):
    """Flip any face of the convex piece built since face index f0 whose normal points inward."""
    ids = {i for f in m.faces[f0:] for i in f}
    c = tuple(sum(m.vertices[i - 1][k] for i in ids) / len(ids) for k in range(3))
    for fi in range(f0, len(m.faces)):
        f = m.faces[fi]
        p = [m.vertices[i - 1] for i in f]
        n = (lambda a, b: (a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]))(
            tuple(x - y for x, y in zip(p[1], p[0])), tuple(x - y for x, y in zip(p[2], p[0])))
        fc = tuple(sum(q[k] for q in p) / len(p) for k in range(3))
        if sum(a * (b - cc) for a, b, cc in zip(n, fc, c)) < 0:
            m.faces[fi] = tuple(reversed(f))


def spine_segment(m, t, d, sr, ya, yb, color, grow=0.0, sides=12):
    m.piece('spine'); f0 = len(m.faces)
    ring = []
    for j in range(sides + 1):
        ph = math.pi * j / sides
        ring.append((t / 2 - (t / 2 + grow) * math.cos(ph), d - sr + (sr + grow) * math.sin(ph)))
    lo = [m.v((x, ya, z), color) for x, z in ring]
    hi = [m.v((x, yb, z), color) for x, z in ring]
    for j in range(sides):
        m.face(lo[j], lo[j + 1], hi[j + 1], hi[j])
    m.face(lo[-1], lo[0], hi[0], hi[-1])                       # flat inner face
    m.face(*[m.v((x, ya, z), color) for x, z in ring])
    m.face(*[m.v((x, yb, z), color) for x, z in ring])
    orient_convex(m, f0)
    m.end_piece()


def make_book(xf, t, h, d, rng, leather=None):
    """Book in local coords: thickness x in [0,t], height y in [0,h], depth z in [0,d], spine at z=d."""
    m = books; m.xf = xf
    leather = rng.random() < 0.38 if leather is None else leather
    col = rng.choice(LEATHER if leather else CLOTH)
    col = mul(col, rng.uniform(0.85, 1.12))
    bt = clamp(t * 0.1, 0.0018, 0.003); ov = 0.0025
    sr = min(0.0055, t * 0.22)
    box(m, (0, 0, 0), (bt, h, d - sr), col, 'cover')
    box(m, (t - bt, 0, 0), (t, h, d - sr), col, 'cover')
    gilt = leather and rng.random() < 0.5
    page = mul(PAGES, rng.uniform(0.9, 1.03))
    box(m, (bt, ov, ov), (t - bt, h - ov, d - sr + 0.0005),
        lambda p, gilt=gilt: GOLD if gilt and p[1] > h - ov - 1e-6 else page, 'pages')
    # spine bands, bottom to top
    if leather:
        hubs = [0.16, 0.30, 0.44, 0.58, 0.72, 0.86] if h > 0.2 else [0.25, 0.5, 0.75]
        cuts = []
        for k, f in enumerate(hubs):
            cuts.append((f * h - 0.004, f * h + 0.004, mul(col, 0.8), 0.0016))
        title = (hubs[0] * h + 0.006, hubs[1] * h - 0.006) if len(hubs) > 3 else None
        y = 0.0
        for a, b, c, g in cuts:
            if a > y:
                band = mul(col, 0.92)
                if title and abs(y - (hubs[0] * h + 0.004)) < 1e-6:
                    spine_segment(m, t, d, sr, y, y + 0.006, band)
                    spine_segment(m, t, d, sr, y + 0.006, a - 0.006, (0.12, 0.05, 0.03) if rng.random() < 0.5 else GOLD)
                    spine_segment(m, t, d, sr, a - 0.006, a, band)
                else:
                    spine_segment(m, t, d, sr, y, a, band)
            spine_segment(m, t, d, sr, a, b, c, g)
            y = b
        spine_segment(m, t, d, sr, y, h, mul(col, 0.92))
    else:
        label_lo = rng.uniform(0.62, 0.72) * h
        label_hi = label_lo + rng.uniform(0.08, 0.14) * h
        marks = sorted({0.0, 0.035 * h, 0.035 * h + 0.003, label_lo, label_hi, h - 0.035 * h - 0.003, h - 0.035 * h, h})
        light = add(mul(col, 0.4), (0.5, 0.47, 0.4))
        for a, b in zip(marks, marks[1:]):
            mid = (a + b) / 2
            if b - a < 0.0035:
                c = GOLD
            elif label_lo <= mid <= label_hi:
                c = light if rng.random() < 0.6 else GOLD
            else:
                c = col
            spine_segment(m, t, d, sr, a, b, c)
    m.xf = None


def upright(x, y, z_front, t, h, d, rng, lean=0.0):
    make_book(Xform(origin=(x, y, z_front - d), roll=lean), t, h, d, rng)


def fill(y, hlim, x0, x1, rng, lean_ok=True, size=(0.62, 0.96), depth=(0.15, 0.235)):
    """Upright books from x0 to x1; hlim(x) is the free height above y at x."""
    x = x0
    while True:
        run = rng.randint(4, 11)
        for _ in range(run):
            t = rng.uniform(0.017, 0.048)
            if x + t > x1: return x
            hmax = min(hlim(x), hlim(x + t)) - 0.008
            h = min(rng.uniform(*size) * hmax, hmax)
            d = min(rng.uniform(*depth), 0.30)
            upright(x, y, FRONT - 0.004 - rng.uniform(0, 0.012), t, h, d, rng)
            x += t + rng.uniform(0.0, 0.0015)
        if lean_ok and rng.random() < 0.45 and x + 0.07 < x1:
            t = rng.uniform(0.02, 0.035); hmax = min(hlim(x), hlim(x + 0.07)) - 0.03
            h = rng.uniform(0.7, 0.9) * hmax; d = rng.uniform(0.15, 0.21)
            ang = rng.uniform(10, 18)
            px = x + h * math.sin(math.radians(ang)) + 0.001
            upright(px, y, FRONT - 0.01, t, h, d, rng, lean=ang)
            x = px + t * math.cos(math.radians(ang)) + rng.uniform(0.012, 0.04)
        elif rng.random() < 0.3:
            x += rng.uniform(0.004, 0.02)


def stack(x, y, count, rng, length=(0.17, 0.25)):
    """Books lying flat, spines facing out, slightly askew."""
    for _ in range(count):
        t = rng.uniform(0.018, 0.04); L = rng.uniform(*length); d = rng.uniform(0.13, min(0.2, L * 0.9))
        jitter = rng.uniform(-0.012, 0.012)
        yaw = rng.uniform(-5, 5)
        make_book(Xform(origin=(x + jitter, y + t, FRONT - 0.008 - d - rng.uniform(0, 0.01)), roll=-90, yaw=yaw),
                  t, L, d, rng)
        y += t
        length = (length[0] * 0.95, length[1] * 0.95)
    return y


def free(y_bottom, y_top):
    return lambda x: y_top - y_bottom


rngb = random.Random(77)
c1 = (WAIST_Y1, SHELVES[0] - SHELF_T / 2)
c2 = (SHELVES[0] + SHELF_T / 2, SHELVES[1] - SHELF_T / 2)
c3 = (SHELVES[1] + SHELF_T / 2, SHELVES[2] - SHELF_T / 2)
c4 = (SHELVES[2] + SHELF_T / 2, FRIEZE_Y0)

# shelf 1: tall folios, then a stack with a bowl on top
fill(c1[0], free(*c1), -0.468, 0.13, rngb, size=(0.72, 0.97), depth=(0.19, 0.25))
top1 = stack(0.17, c1[0], 4, rngb, (0.24, 0.29))
# shelf 2: books, brass bookend, ginger jar
end2 = fill(c2[0], free(*c2), -0.468, 0.26, rngb)
be = end2 + 0.002
box(brass, (be, c2[0], -0.02), (be + 0.0035, c2[0] + 0.15, 0.13), BRASS, 'bookend plate')
box(brass, (be - 0.10, c2[0], -0.02), (be + 0.0035, c2[0] + 0.003, 0.13), BRASS, 'bookend base')
lathe(brass, (be + 0.0035, c2[0] + 0.12, 0.055), (1, 0, 0),
      profile([(0, 0.014), (0.002, 0.012), (0.004, 0.008), (0.0055, 0.002)], 3), 24, BRASS, petals(8, 0.2), 'bookend boss')
# shelf 3: a stack at the left, then books with a few leaning
top3 = stack(-0.44, c3[0], 5, rngb, (0.19, 0.24))
fill(c3[0], free(*c3), -0.185, 0.468, rngb)
# shelf 4 (under the arched valance): small volumes and a vase
fill(c4[0], lambda x: valance_bottom(x) - c4[0], -0.468, 0.17, rngb, size=(0.7, 0.95), depth=(0.12, 0.18))

# ============================================================================= CERAMICS
COBALT, CREAM_GLAZE, CELADON = (0.09, 0.17, 0.47), (0.90, 0.88, 0.80), (0.55, 0.68, 0.58)


def vase_color(p, h, a):
    band = 0.5 + 0.5 * math.sin(a * 8 + h * 140)
    if 0.045 < h < 0.095:
        return COBALT if band > 0.55 else CREAM_GLAZE
    return COBALT if h > 0.11 or h < 0.012 else CREAM_GLAZE


lathe(ceramic, (0.33, c4[0], 0.02), (0, 1, 0),
      profile([(0, 0.0005), (0.0005, 0.024), (0.004, 0.026, 'sharp'), (0.02, 0.034), (0.05, 0.043), (0.075, 0.040),
               (0.098, 0.026), (0.112, 0.016), (0.124, 0.017), (0.130, 0.022, 'sharp'), (0.132, 0.019),
               (0.125, 0.013), (0.11, 0.011)], 5), 40, vase_color, label='vase')
# ginger jar with lid on shelf 2
jx = 0.39
lathe(ceramic, (jx, c2[0], 0.03), (0, 1, 0),
      profile([(0, 0.0005), (0.0005, 0.028), (0.004, 0.03, 'sharp'), (0.03, 0.045), (0.065, 0.05), (0.095, 0.042),
               (0.112, 0.03), (0.117, 0.027, 'sharp'), (0.117, 0.0005)], 5), 40,
      lambda p, h, a: CELADON if (h < 0.03 or h > 0.1) else mul(CELADON, 0.85 + 0.15 * math.sin(a * 6)),
      label='jar')
lathe(ceramic, (jx, c2[0] + 0.116, 0.03), (0, 1, 0),
      profile([(0, 0.0005), (0.0002, 0.031), (0.006, 0.030), (0.016, 0.022), (0.02, 0.012), (0.024, 0.009, 'sharp'),
               (0.026, 0.010), (0.032, 0.006), (0.034, 0.0005)], 4), 36, mul(CELADON, 0.95), label='lid')
# glazed bowl on the stack (thin wall: out, over the rim, back down inside)
lathe(ceramic, (0.29, top1, 0.06), (0, 1, 0),
      profile([(0, 0.0005), (0.0005, 0.03, 'sharp'), (0.006, 0.034), (0.03, 0.062), (0.05, 0.078),
               (0.054, 0.079, 'sharp'), (0.054, 0.074), (0.035, 0.064), (0.012, 0.035), (0.006, 0.0005)], 5), 48,
      lambda p, h, a: (0.62, 0.28, 0.16) if h < 0.02 else (0.80, 0.42, 0.20), label='bowl')


# ============================================================================= WRITE + CHECK
OUT.mkdir(parents=True, exist_ok=True)
bad = []
for m in (wood, books, brass, ceramic):
    for label, vol in m.signed_volumes():
        if vol <= 0: bad.append((m.title, label, vol))
summary = [wood.save(OUT / 'bookshelf_walnut.obj'), books.save(OUT / 'bookshelf_books.obj'),
           brass.save(OUT / 'bookshelf_brass.obj'), ceramic.save(OUT / 'bookshelf_ceramic.obj')]
(OUT / 'manifest.json').write_text(json.dumps({'parts': summary}, indent=2))
print(json.dumps(summary, indent=2))
allv = [p for m in (wood, books, brass, ceramic) for p in m.vertices]
print('bounds', [round(min(p[k] for p in allv), 3) for k in range(3)], [round(max(p[k] for p in allv), 3) for k in range(3)])
print('inside-out pieces:', len(bad))
for b in bad[:20]: print('  ', b)
