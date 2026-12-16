"""Generate a detailed upholstered walnut armchair as vertex-colored OBJ parts.

Output goes to assets/generated/chair/ in chair-local metres (floor at y=0,
front facing +z). Import the parts over MCP with `import_model`, then place
them with `transform_object`. Only Python's standard library is needed.

Parts:
  chair_walnut.obj  turned front legs + arm posts, sabre rear legs/stiles,
                    serpentine seat rails, bowed crest rail, spindles,
                    scrolled arms, H-stretcher, rosettes and finials
  chair_velvet.obj  diamond-tufted seat cushion, arm pads, piping, buttons
  chair_brass.obj   nailhead trim, front-foot ferrules, rear-foot shoes
"""
import json
import math
import random
from pathlib import Path

R = random.Random(20261110)
TAU = math.tau
OUT = Path(__file__).resolve().parents[1] / 'assets/generated/chair'


# ----------------------------------------------------------------------------- math
def add(a, b): return tuple(x + y for x, y in zip(a, b))
def sub(a, b): return tuple(x - y for x, y in zip(a, b))
def mul(a, s): return tuple(x * s for x in a)
def dot(a, b): return sum(x * y for x, y in zip(a, b))
def cross(a, b): return (a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0])
def length(v): return math.sqrt(dot(v, v))
def unit(v): return mul(v, 1 / max(1e-12, length(v)))
def lerp(a, b, t): return a + (b - a) * t
def mix(a, b, t): return add(mul(a, 1 - t), mul(b, t))
def clamp(x, lo, hi): return max(lo, min(hi, x))
def smoothstep(e0, e1, x):
    t = clamp((x - e0) / (e1 - e0), 0, 1)
    return t * t * (3 - 2 * t)


def catmull(ctrl, per_seg=8):
    """Catmull-Rom spline through every control point (tuples of any dimension)."""
    pts = [tuple(c) for c in ctrl]
    ext = [sub(mul(pts[0], 2), pts[1])] + pts + [sub(mul(pts[-1], 2), pts[-2])]
    out = []
    for i in range(1, len(ext) - 2):
        p0, p1, p2, p3 = ext[i-1], ext[i], ext[i+1], ext[i+2]
        for s in range(per_seg):
            t = s / per_seg
            t2, t3 = t*t, t*t*t
            out.append(tuple(0.5 * (2*b + (-a + c)*t + (2*a - 5*b + 4*c - d)*t2 + (-a + 3*b - 3*c + d)*t3)
                             for a, b, c, d in zip(p0, p1, p2, p3)))
    out.append(pts[-1])
    return out


def piecewise(pairs, x):
    """Linear interpolation through sorted (x, y) pairs."""
    if x <= pairs[0][0]: return pairs[0][1]
    for (x0, y0), (x1, y1) in zip(pairs, pairs[1:]):
        if x <= x1: return lerp(y0, y1, (x - x0) / (x1 - x0))
    return pairs[-1][1]


# ----------------------------------------------------------------------------- mesh
class Mesh:
    def __init__(self, title):
        self.title = title; self.vertices = []; self.colors = []; self.faces = []

    def v(self, p, c):
        self.vertices.append(p); self.colors.append(tuple(clamp(x, 0, 1) for x in c))
        return len(self.vertices)

    def face(self, *ids): self.faces.append(ids)

    def save(self, name):
        path = OUT / name
        with path.open('w') as f:
            f.write(f'# {self.title}: vertex-colored geometry, metres, chair-local\n')
            for p, c in zip(self.vertices, self.colors):
                f.write('v ' + ' '.join(f'{x:.6f}' for x in (*p, *c)) + '\n')
            for ids in self.faces:
                f.write('f ' + ' '.join(map(str, ids)) + '\n')
        return {'file': name, 'vertices': len(self.vertices), 'faces': len(self.faces)}


wood = Mesh('Walnut frame'); velvet = Mesh('Velvet upholstery'); brass = Mesh('Brass hardware')

WALNUT = (0.40, 0.225, 0.115)
VELVET = (0.075, 0.30, 0.215)
BRASS = (0.86, 0.66, 0.32)


def wood_tone():
    """Each board gets a slightly different tone, like real matched lumber."""
    k = R.uniform(0.9, 1.08)
    warm = R.uniform(-0.02, 0.02)
    base = (WALNUT[0] * k + warm, WALNUT[1] * k, WALNUT[2] * k - warm * 0.5)
    phase = R.uniform(0, 100)

    def color(p, *_):
        streak = 1 + 0.06 * math.sin(p[1] * 37 + p[0] * 11 + phase) + 0.035 * math.sin(p[2] * 91 + phase * 2)
        return mul(base, streak)
    return color


def frame_for(axis, ref=None):
    A = unit(axis)
    if ref is None: ref = (0, 0, 1) if abs(A[2]) < 0.9 else (1, 0, 0)
    U = unit(cross(A, ref)); V = cross(A, U)          # U x V = A
    return A, U, V


# ----------------------------------------------------------------------------- lathe
def profile(ctrl, per_seg=5):
    """ctrl: list of (h, r) or (h, r, 'sharp'). Smooth spans are Catmull-Rom'd;
    sharp points split the spline and duplicate the ring for a crisp edge."""
    spans, cur = [], []
    for c in ctrl:
        cur.append((c[0], c[1]))
        if len(c) > 2 and c[2] == 'sharp' and len(cur) > 1:
            spans.append(cur); cur = [(c[0], c[1])]
    if len(cur) > 1: spans.append(cur)
    out = []
    for si, span in enumerate(spans):
        pts = catmull(span, per_seg) if len(span) > 2 else span
        if si > 0: out.append(None)                      # break marker -> duplicated ring
        out.extend(pts)
    return out


def lathe(m, origin, axis, prof, sides=32, color=None, rmod=None, caps=(True, True), ref=None):
    A, U, V = frame_for(axis, ref)
    color = color or (lambda p, *_: WALNUT)
    strips, cur = [], []
    for item in prof:
        if item is None:
            strips.append(cur); cur = [cur[-1]]; continue
        cur.append(item)
    strips.append(cur)
    first_ring = last_ring = None
    for strip in strips:
        prev = None
        for h, r in strip:
            ring = []
            for j in range(sides):
                a = TAU * j / sides
                rr = max(r * (rmod(a, h) if rmod else 1), 0.0)
                p = add(add(origin, mul(A, h)), add(mul(U, math.cos(a) * rr), mul(V, math.sin(a) * rr)))
                ring.append((m.v(p, color(p, h, a)), p))
            if prev:
                for j in range(sides):
                    k = (j + 1) % sides
                    m.face(prev[j][0], prev[k][0], ring[k][0], ring[j][0])
            if first_ring is None: first_ring = ring
            last_ring = ring; prev = ring
    # caps use duplicated vertices so the rim stays crisp
    for ring, flip, on in ((first_ring, True, caps[0]), (last_ring, False, caps[1])):
        if not on: continue
        ids = [m.v(p, m.colors[i - 1]) for i, p in ring]
        m.face(*(reversed(ids) if flip else ids))


def lathe_between(m, a, b, prof_norm, sides=24, color=None, extend=0.0):
    """Turn a part between two points; prof_norm uses h in [0,1]."""
    axis = sub(b, a); L = length(axis); d = unit(axis)
    a2 = sub(a, mul(d, extend)); L2 = L + 2 * extend
    prof = [None if q is None else (q[0] * L2, q[1]) for q in prof_norm]
    lathe(m, a2, d, prof, sides, color)


# ----------------------------------------------------------------------------- sweep
def rrect(w, h, n=5.0, k=32):
    pts = []
    for j in range(k):
        t = TAU * j / k
        c, s = math.cos(t), math.sin(t)
        pts.append((w / 2 * math.copysign(abs(c) ** (2 / n), c), h / 2 * math.copysign(abs(s) ** (2 / n), s)))
    return pts


def circle(r, k=12): return [(r * math.cos(TAU * j / k), r * math.sin(TAU * j / k)) for j in range(k)]


def sweep(m, path, section, hint, color, closed=False, caps=True):
    """section(i, t) -> CCW loop of (a, b) in (side, up) where side = hint x T."""
    n = len(path); rings = []
    for i, p in enumerate(path):
        if closed: T = unit(sub(path[(i + 1) % n], path[(i - 1) % n]))
        else: T = unit(sub(path[min(i + 1, n - 1)], path[max(i - 1, 0)]))
        h = hint(i, T) if callable(hint) else hint
        side = unit(cross(h, T)); up = cross(T, side)
        t = i / (n - 1) if n > 1 else 0
        ring = []
        for a, b in section(i, t):
            q = add(p, add(mul(side, a), mul(up, b)))
            ring.append((m.v(q, color(q, t)), q))
        rings.append(ring)
    pairs = list(zip(rings, rings[1:])) + ([(rings[-1], rings[0])] if closed else [])
    for ra, rb in pairs:
        k = len(ra)
        for j in range(k):
            jj = (j + 1) % k
            m.face(ra[j][0], ra[jj][0], rb[jj][0], rb[j][0])
    if caps and not closed:
        for ring, flip in ((rings[0], True), (rings[-1], False)):
            ids = [m.v(q, m.colors[i - 1]) for i, q in ring]
            m.face(*(reversed(ids) if flip else ids))


# ----------------------------------------------------------------------------- rounded box grid
def rounded_box(m, half, r, counts, deform, color):
    """Uniformly gridded rounded box (shared verts => smooth). deform(p, n) -> (p', extra)."""
    hx, hy, hz = half; nx, ny, nz = counts; cache = {}

    def vid(i, j, k):
        key = (i, j, k)
        if key not in cache:
            q = (-hx + 2 * hx * i / nx, -hy + 2 * hy * j / ny, -hz + 2 * hz * k / nz)
            inner = (clamp(q[0], -hx + r, hx - r), clamp(q[1], -hy + r, hy - r), clamp(q[2], -hz + r, hz - r))
            nrm = unit(sub(q, inner))
            p, extra = deform(add(inner, mul(nrm, r)), nrm)
            cache[key] = m.v(p, color(p, nrm, extra))
        return cache[key]

    for j in range(ny):
        for k in range(nz):
            m.face(vid(nx, j, k), vid(nx, j + 1, k), vid(nx, j + 1, k + 1), vid(nx, j, k + 1))
            m.face(vid(0, j, k), vid(0, j, k + 1), vid(0, j + 1, k + 1), vid(0, j + 1, k))
    for i in range(nx):
        for k in range(nz):
            m.face(vid(i, ny, k), vid(i, ny, k + 1), vid(i + 1, ny, k + 1), vid(i + 1, ny, k))
            m.face(vid(i, 0, k), vid(i + 1, 0, k), vid(i + 1, 0, k + 1), vid(i, 0, k + 1))
    for i in range(nx):
        for j in range(ny):
            m.face(vid(i, j, nz), vid(i + 1, j, nz), vid(i + 1, j + 1, nz), vid(i, j + 1, nz))
            m.face(vid(i, j, 0), vid(i, j + 1, 0), vid(i + 1, j + 1, 0), vid(i + 1, j, 0))


def seam_loop(hx, hy, hz, r, top=True, per_edge=60, per_corner=10):
    """Points on the 45-degree line of a rounded box's top/bottom edge, CCW from above."""
    ix, iz = hx - r, hz - r
    yv = (hy - r) + r * 0.7071 * (1 if top else -1)
    pts = []
    corners = [((ix, iz), 0.0), ((-ix, iz), 0.5 * math.pi), ((-ix, -iz), math.pi), ((ix, -iz), 1.5 * math.pi)]
    # walk +x+z corner -> -x+z ... going around with angle increasing (x=cos, z=sin)
    for ci, ((cx, cz), a0) in enumerate(corners):
        for s in range(per_corner):
            a = a0 + 0.5 * math.pi * s / per_corner
            pts.append((cx + r * 0.7071 * math.cos(a), yv, cz + r * 0.7071 * math.sin(a)))
        nx_, nz_ = corners[(ci + 1) % 4][0]
        a = a0 + 0.5 * math.pi
        sx, sz = cx + r * 0.7071 * math.cos(a), cz + r * 0.7071 * math.sin(a)
        ex, ez = nx_ + r * 0.7071 * math.cos(a), nz_ + r * 0.7071 * math.sin(a)
        for s in range(per_edge):
            t = s / per_edge
            pts.append((lerp(sx, ex, t), yv, lerp(sz, ez, t)))
    return pts


# ============================================================================= DIMENSIONS
FRONT_X, FRONT_Z = 0.25, 0.22          # front leg centres
REAR_X = 0.22                           # rear leg/stile centre at the seat
SEAT_TOP, RAIL_H = 0.43, 0.09
BLOCK = 0.055                           # front leg block (square)
ARM_Y = 0.665                           # armrest centreline at the front

# Rear leg + stile centreline (x, y, z) — sabre leg raking back, stile leaning back.
REAR_CTRL = [(0.229, 0.0, -0.305), (0.225, 0.15, -0.262), (0.22, 0.34, -0.222), (0.22, 0.43, -0.214),
             (0.22, 0.60, -0.232), (0.22, 0.80, -0.268), (0.22, 0.99, -0.305)]
REAR_PATH = catmull(REAR_CTRL, 10)


def stile_z(y):
    return piecewise([(p[1], p[2]) for p in REAR_PATH], y)


def stile_tangent(y):
    a, b = (0.22, y - 0.01, stile_z(y - 0.01)), (0.22, y + 0.01, stile_z(y + 0.01))
    t = unit(sub(b, a)); return (0.0, t[1], t[2])


# ============================================================================= WALNUT FRAME
# --- front legs: turned, with bun foot, rings, cove, bead and vase -------------
FRONT_LEG = profile([
    (0.026, 0.0160), (0.030, 0.0172, 'sharp'), (0.036, 0.0195), (0.050, 0.0232), (0.064, 0.0195),
    (0.071, 0.0160, 'sharp'), (0.090, 0.0168), (0.150, 0.0190), (0.198, 0.0212, 'sharp'),
    (0.199, 0.0245, 'sharp'), (0.212, 0.0245, 'sharp'), (0.213, 0.0200, 'sharp'), (0.222, 0.0188),
    (0.232, 0.0212, 'sharp'), (0.236, 0.0240), (0.244, 0.0262), (0.252, 0.0240), (0.256, 0.0212, 'sharp'),
    (0.266, 0.0215), (0.284, 0.0262), (0.302, 0.0258), (0.316, 0.0205), (0.322, 0.0190, 'sharp'),
    (0.323, 0.0250, 'sharp'), (0.334, 0.0250, 'sharp'), (0.335, 0.0225), (0.345, 0.0225),
])

# --- arm posts: continuation of the front legs above the seat ------------------
ARM_POST = profile([
    (0.000, 0.0200), (0.008, 0.0225, 'sharp'), (0.012, 0.0225, 'sharp'), (0.014, 0.0185), (0.030, 0.0200),
    (0.060, 0.0245), (0.090, 0.0235), (0.120, 0.0180), (0.140, 0.0150, 'sharp'), (0.146, 0.0190),
    (0.152, 0.0205), (0.158, 0.0185, 'sharp'), (0.172, 0.0160), (0.192, 0.0175), (0.206, 0.0200, 'sharp'),
    (0.207, 0.0215), (0.222, 0.0215),
])

SPINDLE = profile([
    (0.00, 0.0095), (0.04, 0.0125, 'sharp'), (0.065, 0.0125, 'sharp'), (0.075, 0.0090), (0.10, 0.0110),
    (0.125, 0.0090, 'sharp'), (0.20, 0.0105), (0.34, 0.0130), (0.47, 0.0110), (0.56, 0.0082, 'sharp'),
    (0.585, 0.0112), (0.61, 0.0082, 'sharp'), (0.75, 0.0080), (0.90, 0.0092, 'sharp'), (0.915, 0.0118, 'sharp'),
    (0.955, 0.0118, 'sharp'), (0.965, 0.0095), (1.00, 0.0095),
], 4)

SIDE_STRETCHER = profile([
    (0.00, 0.0105), (0.08, 0.0110), (0.14, 0.0140, 'sharp'), (0.16, 0.0140, 'sharp'), (0.175, 0.0110),
    (0.30, 0.0122), (0.50, 0.0150), (0.70, 0.0122), (0.825, 0.0110, 'sharp'), (0.84, 0.0140, 'sharp'),
    (0.86, 0.0140, 'sharp'), (0.92, 0.0110), (1.00, 0.0105),
], 4)

MEDIAL_STRETCHER = profile([
    (0.00, 0.0100), (0.10, 0.0105), (0.30, 0.0118), (0.40, 0.0135, 'sharp'), (0.405, 0.0160, 'sharp'),
    (0.425, 0.0160, 'sharp'), (0.43, 0.0135), (0.50, 0.0185), (0.57, 0.0135, 'sharp'), (0.575, 0.0160, 'sharp'),
    (0.595, 0.0160, 'sharp'), (0.60, 0.0135), (0.70, 0.0118), (0.90, 0.0105), (1.00, 0.0100),
], 4)

ROSETTE = profile([(0.0, 0.0175), (0.0015, 0.0172), (0.0035, 0.0150), (0.0055, 0.0095, 'sharp'),
                   (0.0056, 0.0075), (0.0080, 0.0058), (0.0092, 0.0030), (0.0096, 0.0005)], 3)


def petals(count, depth):
    return lambda a, h: 1 - depth * (0.5 - 0.5 * math.cos(count * a)) ** 0.6


FINIAL = profile([(0.000, 0.0150), (0.008, 0.0130), (0.013, 0.0110, 'sharp'), (0.015, 0.0160, 'sharp'),
                  (0.019, 0.0160, 'sharp'), (0.021, 0.0120), (0.026, 0.0110), (0.034, 0.0170), (0.044, 0.0175),
                  (0.053, 0.0130), (0.059, 0.0060), (0.061, 0.0005)], 4)

STRETCHER_Y = 0.13
blocks_top = SEAT_TOP + 0.015

for sx in (-1, 1):
    fx = sx * FRONT_X
    lathe(wood, (fx, 0, FRONT_Z), (0, 1, 0), FRONT_LEG, 36, wood_tone())
    # square block that takes the seat rails (slightly proud of the rail top)
    sweep(wood, [(fx, 0.343, FRONT_Z), (fx, blocks_top, FRONT_Z)],
          lambda i, t: rrect(BLOCK, BLOCK, 9.0, 40), (0, 0, -1), wood_tone())
    # patera rosettes on the front and outer faces of the block
    for axis in ((0, 0, 1), (sx, 0, 0)):
        o = add((fx, 0.392, FRONT_Z), mul(axis, BLOCK / 2 - 0.0005))
        lathe(wood, o, axis, ROSETTE, 48, lambda p, *_: mul(WALNUT, 0.86), petals(8, 0.28))
    lathe(wood, (fx, blocks_top, FRONT_Z), (0, 1, 0), ARM_POST, 32, wood_tone())

    # rear sabre leg flowing into the back stile
    def rear_section(i, t, sx=sx):
        y = REAR_PATH[i][1]
        w = piecewise([(0, 0.030), (0.40, 0.042), (0.62, 0.040), (0.99, 0.034)], y)
        d = piecewise([(0, 0.034), (0.40, 0.050), (0.62, 0.046), (0.99, 0.040)], y)
        return rrect(w, d, 4.0, 32)
    rpath = [(sx * p[0], p[1], p[2]) for p in REAR_PATH]
    sweep(wood, rpath, rear_section, (0, 0, -1), wood_tone())
    top = rpath[-1]; tan = unit(sub(rpath[-1], rpath[-2]))
    lathe(wood, sub(top, mul(tan, 0.002)), tan, FINIAL, 28, wood_tone())

    # side stretcher between legs
    rear_at = (sx * 0.2245, STRETCHER_Y, -0.268)
    lathe_between(wood, (fx, STRETCHER_Y, FRONT_Z), rear_at, SIDE_STRETCHER, 20, wood_tone(), 0.008)

# medial stretcher joining the side stretchers
mz = -0.02
mx = lerp(FRONT_X, 0.2245, (FRONT_Z - mz) / (FRONT_Z + 0.268))
lathe_between(wood, (-mx, STRETCHER_Y, mz), (mx, STRETCHER_Y, mz), MEDIAL_STRETCHER, 20, wood_tone(), 0.006)


# --- seat rails ---------------------------------------------------------------
def front_rail_z(x): return FRONT_Z + 0.016 * (1 - (x / FRONT_X) ** 2)      # serpentine bow
def front_rail_h(x):                                                          # shaped apron with pendant drop
    u = x / FRONT_X
    return RAIL_H - 0.012 * (math.sin(math.pi * abs(u)) ** 2) + 0.024 * math.exp(-(x / 0.045) ** 2)


xs = [lerp(-FRONT_X, FRONT_X, i / 80) for i in range(81)]
sweep(wood, [(x, SEAT_TOP - front_rail_h(x) / 2, front_rail_z(x)) for x in xs],
      lambda i, t: rrect(0.025, front_rail_h(xs[i]), 6.0, 32), (0, 1, 0), wood_tone())
# cock-bead moulding running along the shaped lower edge of the apron
sweep(wood, [(x, SEAT_TOP - front_rail_h(x) + 0.002, front_rail_z(x) + 0.010) for x in xs[2:-2]],
      lambda i, t: circle(0.0042, 12), (0, 0, 1), lambda p, t: mul(WALNUT, 0.95))
# drop-pendant carving: a small acorn hanging from the apron centre
lathe(wood, (0, SEAT_TOP - front_rail_h(0) + 0.004, front_rail_z(0)), (0, -1, 0),
      profile([(0, 0.010), (0.006, 0.0115), (0.010, 0.0085, 'sharp'), (0.012, 0.0105), (0.022, 0.0095),
               (0.030, 0.0050), (0.034, 0.0005)], 4), 28, wood_tone())

for sx in (-1, 1):
    a = (sx * FRONT_X, SEAT_TOP - RAIL_H / 2, FRONT_Z)
    b = (sx * REAR_X, SEAT_TOP - RAIL_H / 2, stile_z(SEAT_TOP - RAIL_H / 2))
    side_path = [mix(a, b, i / 24) for i in range(25)]
    sweep(wood, side_path, lambda i, t: rrect(0.025, RAIL_H - 0.012 * math.sin(math.pi * t) ** 2, 6.0, 32),
          (0, 1, 0), wood_tone())

back_y = SEAT_TOP - 0.075 / 2
sweep(wood, [(lerp(-REAR_X, REAR_X, i / 20), back_y, stile_z(back_y)) for i in range(21)],
      lambda i, t: rrect(0.024, 0.075, 6.0, 32), (0, 1, 0), wood_tone())


# --- back: bowed crest rail, lower rail and five spindles ------------------------
def bow(x): return 0.032 * (1 - (x / REAR_X) ** 2)


def crest_bottom(x):
    u = x / REAR_X; y = 0.885 + 0.010 * (1 - u * u)
    return (x, y, stile_z(y) - bow(x))


def crest_h(x): u = x / REAR_X; return 0.066 + 0.024 * (1 - u * u) ** 2


crest_xs = [lerp(-REAR_X, REAR_X, i / 90) for i in range(91)]
crest_path = []
for x in crest_xs:
    b = crest_bottom(x); up = stile_tangent(b[1])
    crest_path.append(add(b, mul(up, crest_h(x) / 2)))
sweep(wood, crest_path, lambda i, t: rrect(0.028, crest_h(crest_xs[i]), 5.0, 36),
      lambda i, T: stile_tangent(crest_path[i][1]), wood_tone())

# carved rosette with a ring of beads at the crest centre
cb = crest_bottom(0.0); cup = stile_tangent(cb[1])
fwd = unit(cross((1, 0, 0), cup))
ccen = add(cb, mul(cup, crest_h(0) / 2))
lathe(wood, add(ccen, mul(fwd, 0.0135)), fwd,
      profile([(0, 0.026), (0.002, 0.0255), (0.004, 0.022), (0.0065, 0.014, 'sharp'), (0.0066, 0.010),
               (0.0095, 0.0075), (0.0115, 0.0035), (0.012, 0.0005)], 3),
      64, lambda p, *_: mul(WALNUT, 0.85), petals(12, 0.22))
side_u = unit(cross(cup, fwd))
for k in range(16):
    a = TAU * k / 16
    p = add(add(ccen, mul(fwd, 0.0145)), add(mul(side_u, 0.033 * math.cos(a)), mul(cup, 0.033 * math.sin(a) * 0.8)))
    lathe(wood, p, fwd, profile([(0, 0.0032), (0.0015, 0.0030), (0.0028, 0.0018), (0.0033, 0.0003)], 2), 12,
          lambda p, *_: mul(WALNUT, 0.88))
# carved fan flutes either side of the rosette
for sgn in (-1, 1):
    for k in range(5):
        x0 = sgn * (0.055 + k * 0.022)
        b0 = crest_bottom(x0); u0 = stile_tangent(b0[1])
        hh = crest_h(x0)
        n0 = unit(cross((1, 0, 0), u0))
        p0 = add(add(b0, mul(u0, hh * 0.22)), mul(n0, 0.0145))
        p1 = add(add(b0, mul(u0, hh * 0.78)), mul(n0, 0.0145))
        lathe_between(wood, p0, p1, profile([(0, 0.0005), (0.06, 0.0030), (0.5, 0.0038), (0.94, 0.0030),
                                             (1.0, 0.0005)], 3), 10, lambda p, *_: mul(WALNUT, 0.9))

LOWER_Y = 0.57
LOWER_H = 0.036
lower_xs = [lerp(-REAR_X, REAR_X, i / 60) for i in range(61)]
lower_path = []
for x in lower_xs:
    b = (x, LOWER_Y, stile_z(LOWER_Y) - bow(x))
    lower_path.append(add(b, mul(stile_tangent(LOWER_Y), LOWER_H / 2)))
sweep(wood, lower_path, lambda i, t: rrect(0.024, LOWER_H, 5.0, 32),
      lambda i, T: stile_tangent(LOWER_Y), wood_tone())

for x in (-0.13, -0.065, 0.0, 0.065, 0.13):
    bot = add((x, LOWER_Y, stile_z(LOWER_Y) - bow(x)), mul(stile_tangent(LOWER_Y), LOWER_H))
    lathe_between(wood, bot, crest_bottom(x), SPINDLE, 24, wood_tone(), 0.006)


# --- arms with scrolled knuckles ------------------------------------------------
def arm_path(sx):
    y0 = 0.675
    ctrl = [(sx * 0.215, y0, stile_z(y0)), (sx * 0.235, 0.673, -0.16), (sx * 0.252, 0.669, 0.0),
            (sx * FRONT_X, ARM_Y + 0.001, 0.15), (sx * FRONT_X, ARM_Y, 0.235)]
    pts = catmull(ctrl, 14)
    c = (sx * FRONT_X, ARM_Y - 0.018, 0.235)
    turns = 1.2
    for s in range(1, 61):
        t = s / 60; a = TAU * turns * t; r = lerp(0.018, 0.0065, t)
        pts.append((sx * FRONT_X, c[1] + r * math.cos(a), c[2] + r * math.sin(a)))
    return pts, c


for sx in (-1, 1):
    pts, c = arm_path(sx)
    n_straight = len(pts) - 60

    def arm_section(i, t, n_straight=n_straight):
        if i < n_straight:
            f = i / (n_straight - 1)
            hgt = lerp(0.030, 0.021, smoothstep(0.82, 1.0, f))
            wid = 0.050 - 0.006 * smoothstep(0.0, 0.25, 1 - f) + 0.004 * math.sin(math.pi * f)
        else:
            f = (i - n_straight) / 60
            hgt = lerp(0.021, 0.010, f); wid = lerp(0.050, 0.042, f)
        return rrect(hgt, wid, 4.5, 32)
    sweep(wood, pts, arm_section, (1, 0, 0), wood_tone())
    # volute eyes on both faces of the scroll
    for side in (-1, 1):
        lathe(wood, (c[0] + side * 0.0205, c[1], c[2]), (side, 0, 0),
              profile([(0, 0.0085), (0.0015, 0.0082), (0.0030, 0.0065), (0.0042, 0.0035), (0.0046, 0.0005)], 3),
              24, lambda p, *_: mul(WALNUT, 0.85))


# ============================================================================= VELVET UPHOLSTERY
CUSH_HX, CUSH_HY, CUSH_R = 0.224, 0.034, 0.031
CUSH_FRONT, CUSH_BACK = 0.250, -0.199
CUSH_HZ = (CUSH_FRONT - CUSH_BACK) / 2
CUSH_ZC = (CUSH_FRONT + CUSH_BACK) / 2
BACK_TAPER = 0.195 / CUSH_HX

# diamond tufting grid in unit cushion coordinates
BUTTONS = []
rows = [-0.62, -0.21, 0.21, 0.62]
for ri, zu in enumerate(rows):
    xs_u = [-0.5, 0.0, 0.5] if ri % 2 == 0 else [-0.75, -0.25, 0.25, 0.75]
    for xu in xs_u: BUTTONS.append((xu * CUSH_HX, zu * CUSH_HZ))
PLEATS = []
for i, a in enumerate(BUTTONS):
    for b in BUTTONS[i + 1:]:
        if 0.08 < length(sub(a, b)) < 0.15 and abs(a[1] - b[1]) > 0.05: PLEATS.append((a, b))
# pleats fanning from the outer buttons to the cushion edges
for bx, bz in BUTTONS:
    if abs(bz) > 0.5 * CUSH_HZ: PLEATS.append(((bx, bz), (bx, math.copysign(CUSH_HZ, bz))))
    if abs(bx) > 0.6 * CUSH_HX: PLEATS.append(((bx, bz), (math.copysign(CUSH_HX, bx), bz)))


def seg_dist(p, a, b):
    ab = sub(b, a); t = clamp(dot(sub(p, a), ab) / max(1e-12, dot(ab, ab)), 0, 1)
    return length(sub(p, add(a, mul(ab, t))))


def tuft_depth(x, z):
    d = 0.0
    for bx, bz in BUTTONS:
        d = max(d, 0.017 * math.exp(-((x - bx) ** 2 + (z - bz) ** 2) / 0.021 ** 2))
    crease = 0.0
    for a, b in PLEATS:
        crease = max(crease, 0.0048 * math.exp(-(seg_dist((x, z), a, b) / 0.0055) ** 2))
    return d + crease * (1 - d / 0.02)


def cushion_deform(p, n):
    x, y, z = p
    yu = y / CUSH_HY; xu = x / CUSH_HX; zu = z / CUSH_HZ
    top = clamp((yu - 0.35) / 0.65, 0, 1)
    crown = 0.020 * (1 - xu * xu) * (1 - zu * zu) * clamp((yu + 1) / 2, 0, 1) ** 2
    dent = tuft_depth(x, z) * top
    puff = 0.005 * (1 - yu * yu)                                   # pillowed sides
    x += n[0] * puff; z += n[2] * puff
    y += crown - dent
    taper = lerp(BACK_TAPER, 1.0, clamp((zu + 1) / 2, 0, 1))
    x *= taper
    z += 0.012 * (1 - clamp(xu, -1, 1) ** 2) * clamp(zu, 0, 1)     # follows the serpentine front
    return (x, y + SEAT_TOP + CUSH_HY, z + CUSH_ZC), dent


def velvet_color(p, n, dent):
    shade = 1 - 16 * dent                                           # fold shadowing
    sheen = 1 + 0.22 * (1 - abs(n[1])) ** 2                         # velvet catches light at grazing angles
    nap = 1 + 0.03 * math.sin(p[0] * 210 + p[2] * 170) * math.sin(p[2] * 133 - p[0] * 57)
    return mul(VELVET, shade * sheen * nap)


rounded_box(velvet, (CUSH_HX, CUSH_HY, CUSH_HZ), CUSH_R, (96, 10, 96), cushion_deform, velvet_color)

PIPING = mul(VELVET, 0.8)
for top in (True, False):
    loop = [cushion_deform(q, unit((q[0], q[1] - (CUSH_HY - CUSH_R), q[2])))[0]
            for q in seam_loop(CUSH_HX, CUSH_HY, CUSH_HZ, CUSH_R, top, 70, 12)]
    sweep(velvet, loop, lambda i, t: circle(0.0055, 12), (0, 1, 0), lambda p, t: PIPING, closed=True)

BUTTON = profile([(-0.003, 0.0045), (0.0, 0.0075), (0.0025, 0.0072), (0.0048, 0.0055), (0.0062, 0.0025),
                  (0.0066, 0.0005)], 3)
for bx, bz in BUTTONS:
    p, _ = cushion_deform((bx, CUSH_HY, bz), (0, 1, 0))
    lathe(velvet, sub(p, (0, 0.0015, 0)), (0, 1, 0), BUTTON, 20, lambda p, *_: mul(VELVET, 0.72))

# arm pads on the armrests
PAD_HX, PAD_HY, PAD_HZ, PAD_R = 0.020, 0.0095, 0.125, 0.009
PAD_ZC = 0.035
for sx in (-1, 1):
    apts, _ = arm_path(sx)

    def arm_x(z): return piecewise([(q[2], q[0]) for q in apts[:-60]], z)
    def arm_y(z): return piecewise([(q[2], q[1]) for q in apts[:-60]], z)

    def pad_deform(p, n, arm_x=arm_x, arm_y=arm_y):
        x, y, z = p
        zz = z + PAD_ZC
        crown = 0.004 * (1 - (x / PAD_HX) ** 2) * (1 - (z / PAD_HZ) ** 2) * clamp((y / PAD_HY + 1) / 2, 0, 1) ** 2
        puff = 0.0015 * (1 - (y / PAD_HY) ** 2)
        return (x + n[0] * puff + arm_x(zz), y + crown + arm_y(zz) + 0.015 + PAD_HY - 0.001, zz + n[2] * puff), 0.0
    rounded_box(velvet, (PAD_HX, PAD_HY, PAD_HZ), PAD_R, (16, 6, 72), pad_deform, velvet_color)
    loop = [pad_deform(q, unit((q[0], q[1] - (PAD_HY - PAD_R), q[2])))[0]
            for q in seam_loop(PAD_HX, PAD_HY, PAD_HZ, PAD_R, True, 50, 8)]
    sweep(velvet, loop, lambda i, t: circle(0.0032, 10), (0, 1, 0), lambda p, t: PIPING, closed=True)

    # nailheads along both lower edges of the pad
    for k in range(15):
        z = lerp(-PAD_HZ + 0.008, PAD_HZ - 0.008, k / 14)
        for side in (-1, 1):
            p, _ = pad_deform((side * PAD_HX, -PAD_HY + 0.0035, z), (side, 0, 0))
            lathe(brass, sub(p, (side * 0.001, 0, 0)), (side, 0, 0),
                  profile([(0, 0.0042), (0.0008, 0.0041), (0.0019, 0.0035), (0.0028, 0.0024), (0.0033, 0.0008),
                           (0.0034, 0.0002)], 2), 12, lambda p, *_: BRASS)


# ============================================================================= BRASS HARDWARE
NAIL = profile([(0, 0.0058), (0.0010, 0.0057), (0.0025, 0.0050), (0.0037, 0.0035), (0.0044, 0.0015),
                (0.0046, 0.0002)], 2)


def brass_color(p, *_):
    return mul(BRASS, 1 + 0.06 * math.sin(p[0] * 300 + p[1] * 170 + p[2] * 230))


nail_y = SEAT_TOP - 0.010
# front rail: a tight line of nails following the serpentine bow
n_front = 25
for k in range(n_front):
    x = lerp(-FRONT_X + BLOCK / 2 + 0.008, FRONT_X - BLOCK / 2 - 0.008, k / (n_front - 1))
    z = front_rail_z(x) + 0.0125
    slope = -0.032 * x / FRONT_X ** 2
    nrm = unit((-slope, 0, 1))
    lathe(brass, sub((x, nail_y, z), mul(nrm, 0.0008)), nrm, NAIL, 14, brass_color)
# side rails
for sx in (-1, 1):
    a = (sx * FRONT_X, nail_y, FRONT_Z); b = (sx * REAR_X, nail_y, stile_z(SEAT_TOP - RAIL_H / 2))
    d = unit(sub(b, a)); outward = unit(cross((0, 1, 0), d)) if sx < 0 else unit(cross(d, (0, 1, 0)))
    if outward[0] * sx < 0: outward = mul(outward, -1)
    for k in range(22):
        t = lerp(BLOCK / 2 + 0.008, length(sub(b, a)) - 0.03, k / 21) / length(sub(b, a))
        p = add(mix(a, b, t), mul(outward, 0.0125))
        lathe(brass, sub(p, mul(outward, 0.0008)), outward, NAIL, 14, brass_color)

# front-foot ferrules (cup castings with a bead)
FERRULE = profile([(0.000, 0.0168), (0.0015, 0.0182), (0.004, 0.0188, 'sharp'), (0.022, 0.0190),
                   (0.026, 0.0196, 'sharp'), (0.0275, 0.0208), (0.0305, 0.0208, 'sharp'), (0.032, 0.0185)], 3)
for sx in (-1, 1):
    lathe(brass, (sx * FRONT_X, 0, FRONT_Z), (0, 1, 0), FERRULE, 36, brass_color)
    # rear-foot shoes: a short sleeve swept along the bottom of the sabre leg
    rpath = [(sx * p[0], p[1], p[2]) for p in REAR_PATH]
    shoe = [q for q in rpath if q[1] <= 0.035]

    def shoe_section(i, t, shoe=shoe):
        y = shoe[i][1]
        w = piecewise([(0, 0.030), (0.40, 0.042)], y) + 0.0035
        dd = piecewise([(0, 0.034), (0.40, 0.050)], y) + 0.0035
        return rrect(w, dd, 4.0, 32)
    if len(shoe) >= 2:
        sweep(brass, shoe, shoe_section, (0, 0, -1), brass_color)


# ============================================================================= WRITE
OUT.mkdir(parents=True, exist_ok=True)
summary = [wood.save('chair_walnut.obj'), velvet.save('chair_velvet.obj'), brass.save('chair_brass.obj')]
(OUT / 'manifest.json').write_text(json.dumps({'chair_parts': summary}, indent=2))
print(json.dumps(summary, indent=2))
