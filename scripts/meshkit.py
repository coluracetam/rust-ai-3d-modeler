"""Tiny standard-library mesh kit for writing vertex-colored OBJ parts for rust_modeler.

Winding: every closed piece is wound counter-clockwise seen from outside, so the app's
first-three-vertex face normal points outward. `Mesh.piece()` / `Mesh.end_piece()` bracket
each closed solid so `signed_volumes()` can verify that no piece is inside-out.
"""
import math
import random

TAU = math.tau


# ----------------------------------------------------------------------------- vectors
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
    pts = [tuple(c) for c in ctrl]
    ext = [sub(mul(pts[0], 2), pts[1])] + pts + [sub(mul(pts[-1], 2), pts[-2])]
    out = []
    for i in range(1, len(ext) - 2):
        p0, p1, p2, p3 = ext[i-1], ext[i], ext[i+1], ext[i+2]
        for s in range(per_seg):
            t = s / per_seg; t2, t3 = t*t, t*t*t
            out.append(tuple(0.5 * (2*b + (-a + c)*t + (2*a - 5*b + 4*c - d)*t2 + (-a + 3*b - 3*c + d)*t3)
                             for a, b, c, d in zip(p0, p1, p2, p3)))
    out.append(pts[-1])
    return out


class Xform:
    """Rotation about Y (degrees) then translation; used to place sub-assemblies."""
    def __init__(self, origin=(0, 0, 0), yaw=0.0, roll=0.0, pivot=(0, 0, 0)):
        self.o = origin; self.p = pivot
        self.cy, self.sy = math.cos(math.radians(yaw)), math.sin(math.radians(yaw))
        self.cr, self.sr = math.cos(math.radians(roll)), math.sin(math.radians(roll))

    def __call__(self, q):
        x, y, z = sub(q, self.p)
        x, y = x * self.cr - y * self.sr, x * self.sr + y * self.cr      # roll about Z
        x, z = x * self.cy + z * self.sy, -x * self.sy + z * self.cy      # yaw about Y
        return add(add((x, y, z), self.p), self.o)


# ----------------------------------------------------------------------------- mesh
class Mesh:
    def __init__(self, title):
        self.title = title; self.vertices = []; self.colors = []; self.faces = []
        self.xf = None; self._pieces = []; self._start = None

    def v(self, p, c):
        if self.xf: p = self.xf(p)
        self.vertices.append(p); self.colors.append(tuple(clamp(x, 0, 1) for x in c))
        return len(self.vertices)

    def face(self, *ids): self.faces.append(ids)

    def piece(self, label):
        self._start = (label, len(self.faces))

    def end_piece(self):
        label, f0 = self._start
        self._pieces.append((label, f0, len(self.faces))); self._start = None

    def signed_volumes(self):
        out = []
        for label, f0, f1 in self._pieces:
            vol = 0.0
            for ids in self.faces[f0:f1]:
                p0 = self.vertices[ids[0] - 1]
                for a, b in zip(ids[1:-1], ids[2:]):
                    vol += dot(p0, cross(self.vertices[a - 1], self.vertices[b - 1])) / 6
            out.append((label, vol))
        return out

    def save(self, path):
        with open(path, 'w') as f:
            f.write(f'# {self.title}: vertex-colored geometry, metres\n')
            for p, c in zip(self.vertices, self.colors):
                f.write('v ' + ' '.join(f'{x:.6f}' for x in (*p, *c)) + '\n')
            for ids in self.faces:
                f.write('f ' + ' '.join(map(str, ids)) + '\n')
        return {'file': str(path).rsplit('/', 1)[-1], 'vertices': len(self.vertices), 'faces': len(self.faces)}


# ----------------------------------------------------------------------------- solids
def box(m, mn, mx, color, label='box'):
    """Axis-aligned box with unshared vertices per face (crisp edges). color: rgb or fn(p)."""
    cf = color if callable(color) else (lambda p, c=color: c)
    x0, y0, z0 = mn; x1, y1, z1 = mx
    quads = [
        ((x1, y0, z0), (x1, y1, z0), (x1, y1, z1), (x1, y0, z1)),   # +x
        ((x0, y0, z0), (x0, y0, z1), (x0, y1, z1), (x0, y1, z0)),   # -x
        ((x0, y1, z0), (x0, y1, z1), (x1, y1, z1), (x1, y1, z0)),   # +y
        ((x0, y0, z0), (x1, y0, z0), (x1, y0, z1), (x0, y0, z1)),   # -y
        ((x0, y0, z1), (x1, y0, z1), (x1, y1, z1), (x0, y1, z1)),   # +z
        ((x0, y0, z0), (x0, y1, z0), (x1, y1, z0), (x1, y0, z0)),   # -z
    ]
    m.piece(label)
    for q in quads:
        m.face(*[m.v(p, cf(p)) for p in q])
    m.end_piece()


def raised_panel(m, center, u, v, n, w, h, bevel, rise, color, label='panel'):
    """Frustum slab: base w x h on the surface at `center`, top inset by `bevel`, raised `rise` along n."""
    u, v, n = unit(u), unit(v), unit(n)
    if dot(cross(u, v), n) < 0: v = mul(v, -1)
    cf = color if callable(color) else (lambda p, c=color: c)

    def P(a, b, r): return add(center, add(add(mul(u, a), mul(v, b)), mul(n, r)))
    base = [P(-w/2, -h/2, 0), P(w/2, -h/2, 0), P(w/2, h/2, 0), P(-w/2, h/2, 0)]
    top = [P(-w/2 + bevel, -h/2 + bevel, rise), P(w/2 - bevel, -h/2 + bevel, rise),
           P(w/2 - bevel, h/2 - bevel, rise), P(-w/2 + bevel, h/2 - bevel, rise)]
    m.piece(label)
    m.face(*[m.v(p, cf(p)) for p in top])
    m.face(*[m.v(p, cf(p)) for p in reversed(base)])
    for i in range(4):
        j = (i + 1) % 4
        m.face(*[m.v(p, cf(p)) for p in (base[i], base[j], top[j], top[i])])
    m.end_piece()


def profile(ctrl, per_seg=5):
    """(h, r) or (h, r, 'sharp') control points -> sampled lathe profile with ring breaks."""
    spans, cur = [], []
    for c in ctrl:
        cur.append((c[0], c[1]))
        if len(c) > 2 and c[2] == 'sharp' and len(cur) > 1:
            spans.append(cur); cur = [(c[0], c[1])]
    if len(cur) > 1: spans.append(cur)
    out = []
    for si, span in enumerate(spans):
        pts = catmull(span, per_seg) if len(span) > 2 else span
        if si > 0: out.append(None)
        out.extend(pts)
    return out


def frame_for(axis, ref=None):
    A = unit(axis)
    if ref is None: ref = (0, 0, 1) if abs(A[2]) < 0.9 else (1, 0, 0)
    U = unit(cross(A, ref)); V = cross(A, U)
    return A, U, V


def lathe(m, origin, axis, prof, sides, color, rmod=None, label='lathe'):
    A, U, V = frame_for(axis)
    cf = color if callable(color) else (lambda p, *a, c=color: c)
    strips, cur = [], []
    for item in prof:
        if item is None:
            strips.append(cur); cur = [cur[-1]]; continue
        cur.append(item)
    strips.append(cur)
    m.piece(label)
    first = last = None
    for strip in strips:
        prev = None
        for h, r in strip:
            ring = []
            for j in range(sides):
                a = TAU * j / sides
                rr = r * (rmod(a, h) if rmod else 1)
                p = add(add(origin, mul(A, h)), add(mul(U, math.cos(a) * rr), mul(V, math.sin(a) * rr)))
                ring.append((m.v(p, cf(p, h, a)), p))
            if prev:
                for j in range(sides):
                    k = (j + 1) % sides
                    m.face(prev[j][0], prev[k][0], ring[k][0], ring[j][0])
            first = first or ring; last = ring; prev = ring
    for ring, flip in ((first, True), (last, False)):
        ids = [i for i, _ in ring]
        # watertight cap fanned from a centre vertex (already in world space, so bypass xf)
        centre = tuple(sum(m.vertices[i - 1][k] for i in ids) / len(ids) for k in range(3))
        m.vertices.append(centre); m.colors.append(m.colors[ids[0] - 1])
        cid = len(m.vertices)
        for j in range(len(ids)):
            a, b = ids[j], ids[(j + 1) % len(ids)]
            m.face(cid, b, a) if flip else m.face(cid, a, b)
    m.end_piece()


def molding_run(m, prof, start, end, outward, up, color, miter_start=True, miter_end=True,
                label='molding'):
    """Extrude a CCW (a=outward, b=up) profile loop along start->end against a case face.
    Mitered ends extend by `a` so runs meet cleanly at outside corners."""
    outward, up = unit(outward), unit(up)
    need = cross(outward, up)
    d = unit(sub(end, start))
    if dot(d, need) < 0:
        start, end = end, start; miter_start, miter_end = miter_end, miter_start
        d = mul(d, -1)
    cf = color if callable(color) else (lambda p, c=color: c)
    n = len(prof)

    def ring(base, sign, miter):
        pts = []
        for a, b in prof:
            ext = a * sign if miter else 0.0
            pts.append(add(add(base, mul(d, ext)), add(mul(outward, a), mul(up, b))))
        return pts
    r0 = ring(start, -1, miter_start); r1 = ring(end, 1, miter_end)
    # duplicate vertices at sharp profile corners so flats stay flat
    def turn(i):
        a0, a1, a2 = prof[i - 1], prof[i], prof[(i + 1) % n]
        e1 = unit((a1[0] - a0[0], a1[1] - a0[1])); e2 = unit((a2[0] - a1[0], a2[1] - a1[1]))
        return e1[0] * e2[0] + e1[1] * e2[1]
    sharp = [turn(i) < 0.85 for i in range(n)]
    m.piece(label)
    ids0, ids1 = [], []
    for i in range(n):
        if sharp[i]:
            ids0.append((m.v(r0[i], cf(r0[i])), m.v(r0[i], cf(r0[i]))))
            ids1.append((m.v(r1[i], cf(r1[i])), m.v(r1[i], cf(r1[i]))))
        else:
            a = m.v(r0[i], cf(r0[i])); b = m.v(r1[i], cf(r1[i]))
            ids0.append((a, a)); ids1.append((b, b))
    for i in range(n):
        j = (i + 1) % n
        # segment i -> j uses the "outgoing" copy at i and "incoming" copy at j
        m.face(ids0[i][1], ids0[j][0], ids1[j][0], ids1[i][1])
    for rr, flip in ((r0, True), (r1, False)):
        cen = tuple(sum(p[k] for p in rr) / n for k in range(3))
        cid = m.v(cen, cf(cen))
        caps = [m.v(p, cf(p)) for p in rr]
        for i in range(n):
            a, b = caps[i], caps[(i + 1) % n]
            m.face(cid, b, a) if flip else m.face(cid, a, b)
    m.end_piece()


def tube(m, path, radius, sides, color, label='tube'):
    """Closed circular tube along an open path, with flat caps."""
    cf = color if callable(color) else (lambda p, c=color: c)
    m.piece(label)
    rings = []
    for i, p in enumerate(path):
        T = unit(sub(path[min(i + 1, len(path) - 1)], path[max(i - 1, 0)]))
        _, U, V = frame_for(T)
        r = radius(i / (len(path) - 1)) if callable(radius) else radius
        rings.append([m.v(add(p, add(mul(U, r * math.cos(TAU * j / sides)), mul(V, r * math.sin(TAU * j / sides)))),
                          cf(p)) for j in range(sides)])
    for a, b in zip(rings, rings[1:]):
        for j in range(sides):
            k = (j + 1) % sides
            m.face(a[j], a[k], b[k], b[j])
    for ring, p, flip in ((rings[0], path[0], True), (rings[-1], path[-1], False)):
        cid = m.v(p, cf(p))
        for j in range(sides):
            a, b = ring[j], ring[(j + 1) % sides]
            m.face(cid, b, a) if flip else m.face(cid, a, b)
    m.end_piece()


def petals(count, depth):
    return lambda a, h: 1 - depth * (0.5 - 0.5 * math.cos(count * a)) ** 0.6
