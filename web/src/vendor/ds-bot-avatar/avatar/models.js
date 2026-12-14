import { box2, capsule, circle2, clipBelow, ellipsoid, mul, polygonDistance, puffy, roundBox, roundCone, rx, ry, rz, mm, smin, sphere } from './sdf.js'

// Myriad's own characters, built for the DS Bot avatar engine. Each one is a signed
// distance in object space (x right, y up, z toward the viewer, about two units across).
// `eyes` are [x, y] spots on the front, found by a ray along -z; `eye` scales the
// capsule. `paints` are decals: a region (negative inside) of the surface point, drawn
// in a fixed color over the body color.
//
// Every character is built on the same round core (CORE) with its eyes at the same
// spots and size, so the set reads as one family; what tells them apart stays small.

// The rest view: face turned to the viewer's right, top tipped toward the viewer.
export const VIEW = Object.freeze({ yaw: 30, pitch: 14, roll: 8 })

export const ORDER = [
  'ball', 'square', 'star', 'triangle', 'hexagon',
  'drop', 'pill', 'heart', 'cloud', 'gem',
  'moon', 'plus', 'pebble', 'peanut', 'slime',
  'ghost', 'chick', 'owl', 'jelly', 'mushroom',
  'sin_pride', 'sin_wrath', 'sin_envy', 'sin_greed', 'sin_sloth', 'sin_gluttony', 'sin_lust',
  'virtue_humility', 'virtue_kindness', 'virtue_patience', 'virtue_diligence', 'virtue_charity', 'virtue_temperance', 'virtue_chastity',
]

const TO_WORLD = mm(rz(VIEW.roll), mm(rx(VIEW.pitch), ry(VIEW.yaw)))
const TO_OBJECT = [0, 1, 2].map(i => [TO_WORLD[0][i], TO_WORLD[1][i], TO_WORLD[2][i]])

const front = (region, z = 0) => p => Math.max(region(p), z - p[2])
const ellipse2 = (cx, cy, ax, ay) => p => (Math.hypot((p[0] - cx) / ax, (p[1] - cy) / ay) - 1) * Math.min(ax, ay)

const CORE = { c: [0, -0.06, 0], r: [0.84, 0.74, 0.72] }
const core = (dy = 0, scale = [1, 1, 1]) => ellipsoid([0, CORE.c[1] + dy, 0], CORE.r.map((r, i) => r * scale[i]))
const EYES = [[-0.26, 0.1], [0.26, 0.1]]
const EYE = 0.96
const eyesAt = (dy = 0, dx = 0) => EYES.map(([x, y]) => [x + Math.sign(x) * dx, y + dy])

// The outlines of the region where f(u, v) < 0, over [lo, hi]² in steps of h: closed
// loops of [u, v] points (marching squares, crossings placed linearly on the edges).
function contours2(f, lo, hi, h) {
  const n = Math.round((hi - lo) / h) + 1
  const val = new Float64Array(n * n)
  for (let j = 0; j < n; j += 1) for (let i = 0; i < n; i += 1) val[j * n + i] = f(lo + i * h, lo + j * h)
  const at = (i, j) => val[j * n + i]
  const cross = (a, b, pa, pb) => {
    const t = a / (a - b)
    return [pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t]
  }
  const points = new Map()
  const links = new Map()
  const link = (a, b) => {
    links.set(a, [...(links.get(a) ?? []), b])
    links.set(b, [...(links.get(b) ?? []), a])
  }
  for (let j = 0; j < n - 1; j += 1) {
    for (let i = 0; i < n - 1; i += 1) {
      const c = [[i, j], [i + 1, j], [i + 1, j + 1], [i, j + 1]]
      const v = c.map(([x, y]) => at(x, y))
      const edges = []
      for (let e = 0; e < 4; e += 1) {
        const a = v[e], b = v[(e + 1) % 4]
        if ((a < 0) === (b < 0)) continue
        const [p, q] = [c[e], c[(e + 1) % 4]]
        const key = p[1] === q[1] ? `h${Math.min(p[0], q[0])},${p[1]}` : `v${p[0]},${Math.min(p[1], q[1])}`
        if (!points.has(key)) points.set(key, cross(a, b, [lo + p[0] * h, lo + p[1] * h], [lo + q[0] * h, lo + q[1] * h]))
        edges.push(key)
      }
      if (edges.length === 2) link(edges[0], edges[1])
      else if (edges.length === 4) { link(edges[0], edges[1]); link(edges[2], edges[3]) }
    }
  }
  const loops = []
  const seen = new Set()
  for (const start of links.keys()) {
    if (seen.has(start)) continue
    const loop = []
    let prev = null
    let at = start
    while (at && !seen.has(at)) {
      seen.add(at)
      loop.push(points.get(at))
      const next = links.get(at).find(k => k !== prev && !seen.has(k))
      prev = at
      at = next
    }
    if (loop.length > 12) loops.push(loop)
  }
  return loops
}

// The Main Bot: the original taiji art (a 120-unit picture: a white disc of radius 48
// with a rolled yin half, two slanted capsule eyes and a rim), laid on a ball. The
// pattern is placed so that the ball at rest looks exactly like the art; the decals
// stick to the ball, so the art turns with it. The body color is the rim.
const TAIJI_INK = '#14171f'
const TAIJI_PAPER = '#ffffff'
function taiji() {
  const R = 0.9
  const k = R / 50.7
  const art = (p) => {
    const w = mul(TO_WORLD, p)
    return [60 + w[0] / k, 60 - w[1] / k, w[2] / k]
  }
  const disc = (u, v, cx, cy, r) => Math.hypot(u - cx, v - cy) - r
  const yin = (u, v) => {
    const half = -((u - 36) * 0.866 - (v - 18.43) * 0.5)
    return Math.min(Math.max(half, -disc(u, v, 50.5, 43.55, 29)), disc(u, v, 74.5, 85.11, 19))
  }
  const part = sign => (p) => {
    const [u, v, z] = art(p)
    return k * Math.max(sign * yin(u, v), disc(u, v, 60, 60, 48), -z)
  }
  const eyeAt = (u, v) => {
    const X = (u - 60) * k
    const Y = (60 - v) * k
    const p = mul(TO_OBJECT, [X, Y, Math.sqrt(R * R - X * X - Y * Y)])
    return [+p[0].toFixed(4), +p[1].toFixed(4)]
  }
  const lift = ([u, v]) => {
    const X = (u - 60) * k
    const Y = (60 - v) * k
    return mul(TO_OBJECT, [X, Y, Math.sqrt(Math.max(0, R * R - X * X - Y * Y))])
  }
  const flat = sign => (u, v) => Math.max(sign * yin(u, v), disc(u, v, 60, 60, 48))
  const curve = (sign, fill) => ({ fill, opacity: 1, loops: contours2(flat(sign), 8, 112, 0.5).map(loop => Float32Array.from(loop.flatMap(lift))) })
  return {
    cell: 0.035,
    sdf: sphere([0, 0, 0], R),
    // The live mark draws the pattern from these traced outlines, so its edges stay
    // smooth; `paints` is what the static table is built from.
    curves: [curve(-1, TAIJI_PAPER), curve(1, TAIJI_INK)],
    paintAll: true,
    eyesOverPaint: true,
    eyes: [eyeAt(64.93, 44.34), eyeAt(87.3, 33.73)],
    eyeBox: [11.2, 23.9],
    eyeTilt: [-22.6, -1.7],
    eyeFills: [TAIJI_INK, TAIJI_PAPER],
    paints: [
      { region: part(-1), fill: TAIJI_PAPER, opacity: 1 },
      { region: part(1), fill: TAIJI_INK, opacity: 1 },
    ],
  }
}

// Flat outlines, puffed into soft slabs: an outline in object units, its corners
// rounded by `round`, half as thick as `half`.
const slab = (profile, half = 0.42, round = 0.24) => puffy(profile, half - round, round)
const poly = points => (x, y) => polygonDistance([points], x, y)
const ngon = (n, r, turn = 90, cy = 0) => Array.from({ length: n }, (_, i) => {
  const a = ((turn + (360 * i) / n) * Math.PI) / 180
  return [Math.cos(a) * r, cy + Math.sin(a) * r]
})
const starPoints = (outer, inner, cy) => Array.from({ length: 10 }, (_, i) => {
  const a = ((90 + 36 * i) * Math.PI) / 180
  const r = i % 2 ? inner : outer
  return [Math.cos(a) * r, cy + Math.sin(a) * r]
})
// A heart `size` across its lobes' height, tip at y = `tip` (Inigo Quilez's 2D heart).
const heart2 = (size, tip) => (x, y) => {
  const px = Math.abs(x) / size
  const py = (y - tip) / size
  if (px + py > 1) return (Math.hypot(px - 0.25, py - 0.75) - Math.SQRT2 / 4) * size
  const m = 0.5 * Math.max(px + py, 0)
  return Math.sqrt(Math.min(px * px + (py - 1) ** 2, (px - m) ** 2 + (py - m) ** 2)) * Math.sign(px - py) * size
}

const union = (...fs) => p => {
  let d = Infinity
  for (let i = 0; i < fs.length; i += 1) d = Math.min(d, fs[i](p))
  return d
}

const torus = (c, R, r, rot) => p => {
  const v = [p[0] - c[0], p[1] - c[1], p[2] - c[2]]
  const q = rot ? mul(rot, v) : v
  return Math.hypot(Math.hypot(q[0], q[2]) - R, q[1]) - r
}

const fourStar = (outer, inner, dy = 0) => Array.from({ length: 8 }, (_, i) => {
  const a = (i * 45 + 90) * Math.PI / 180
  const r = i % 2 ? inner : outer
  return [Math.cos(a) * r, Math.sin(a) * r + dy]
})

export function createModels() {
  const MODELS = {
    ball: {
      sdf: core(0, [1.02, 1.08, 1.04]),
      eyes: eyesAt(),
      eye: EYE,
    },
    square: {
      sdf: roundBox([0, -0.04, 0], [0.78, 0.76, 0.58], 0.34),
      eyes: eyesAt(),
      eye: EYE,
    },
    star: {
      sdf: slab(poly(starPoints(1.04, 0.56, -0.06)), 0.4, 0.2),
      eyes: eyesAt(-0.02),
      eye: EYE,
    },
    triangle: {
      sdf: slab(poly([[0, 0.92], [-1, -0.8], [1, -0.8]]), 0.42, 0.3),
      eyes: eyesAt(-0.2, -0.02),
      eye: EYE,
    },
    hexagon: {
      sdf: slab(poly(ngon(6, 0.94, 90, -0.04)), 0.42, 0.24),
      eyes: eyesAt(),
      eye: EYE,
    },
    drop: {
      sdf: smin(0.3, sphere([0, -0.26, 0], 0.68), roundCone([0, -0.2, 0], [0.02, 0.86, -0.02], 0.5, 0.05)),
      eyes: eyesAt(-0.16),
      eye: EYE,
    },
    pill: {
      sdf: capsule([-0.36, -0.06, 0], [0.36, -0.06, 0], 0.6),
      eyes: eyesAt(),
      eye: EYE,
    },
    heart: {
      sdf: slab(heart2(1.5, -0.9), 0.42, 0.16),
      eyes: eyesAt(0.02),
      eye: EYE,
    },
    cloud: {
      sdf: smin(0.24,
        ellipsoid([-0.06, 0.2, 0], [0.56, 0.54, 0.6]),
        ellipsoid([-0.6, -0.24, 0], [0.42, 0.4, 0.52]),
        ellipsoid([0.56, -0.2, 0], [0.44, 0.44, 0.54]),
        ellipsoid([0, -0.34, 0], [0.7, 0.32, 0.56])),
      eyes: eyesAt(-0.04),
      eye: EYE,
    },
    gem: {
      sdf: slab(poly([[0, 1], [0.86, 0], [0, -1], [-0.86, 0]]), 0.42, 0.3),
      eyes: eyesAt(-0.02, -0.02),
      eye: EYE,
    },
    moon: {
      sdf: slab((x, y) => Math.max(circle2(0, -0.04, 0.94)(x, y), -circle2(0.56, 0.44, 0.7)(x, y)), 0.42, 0.18),
      eyes: [[-0.5, -0.22], [-0.12, -0.24]],
      eye: EYE,
    },
    plus: {
      sdf: slab((x, y) => Math.min(box2(0, -0.04, 0.92, 0.42)(x, y), box2(0, -0.04, 0.42, 0.92)(x, y)), 0.42, 0.3),
      eyes: eyesAt(-0.04, -0.04),
      eye: EYE,
    },
    pebble: {
      sdf: ellipsoid([0, -0.1, 0], [0.96, 0.66, 0.72], -6),
      eyes: eyesAt(-0.02),
      eye: EYE,
    },
    peanut: {
      sdf: smin(0.36,
        ellipsoid([0, 0.38, 0], [0.56, 0.5, 0.56]),
        ellipsoid([0, -0.42, 0], [0.64, 0.5, 0.6])),
      eyes: eyesAt(0.3, -0.04),
      eye: EYE,
    },
    slime: {
      sdf: smin(0.2,
        ellipsoid([0, -0.3, 0], [0.92, 0.5, 0.78]),
        roundCone([0, -0.2, 0], [-0.06, 0.62, 0], 0.58, 0.1)),
      eyes: eyesAt(-0.16),
      eye: EYE,
      paints: [{ region: sphere([-0.36, 0.2, 0.52], 0.12), fill: '#FFFFFF', opacity: 0.6 }],
    },
    ghost: {
      sdf: smin(0.1,
        capsule([0, 0.14, 0], [0, -0.3, 0], 0.7),
        sphere([-0.44, -0.86, 0], 0.22),
        sphere([0, -0.92, 0], 0.22),
        sphere([0.44, -0.86, 0], 0.22),
        ellipsoid([-0.74, -0.14, 0.08], [0.18, 0.1, 0.12], 30),
        ellipsoid([0.74, -0.14, 0.08], [0.18, 0.1, 0.12], -30)),
      eyes: eyesAt(0.06),
      eye: EYE,
    },
    chick: {
      sdf: smin(0.08,
        core(),
        ellipsoid([0.02, 0.76, -0.02], [0.07, 0.16, 0.06], -16),
        ellipsoid([-0.1, 0.72, -0.02], [0.06, 0.12, 0.05], 24),
        ellipsoid([-0.8, -0.14, -0.06], [0.12, 0.24, 0.16], 28),
        ellipsoid([0.8, -0.14, -0.06], [0.12, 0.24, 0.16], -28)),
      eyes: eyesAt(),
      eye: EYE,
      paints: [{ region: front(ellipse2(0, -0.16, 0.1, 0.07), 0.3), fill: '#FFB020', opacity: 1 }],
    },
    owl: {
      sdf: smin(0.08,
        core(0, [1, 1.04, 1]),
        roundCone([-0.46, 0.56, -0.06], [-0.62, 0.86, -0.1], 0.16, 0.04),
        roundCone([0.46, 0.56, -0.06], [0.62, 0.86, -0.1], 0.16, 0.04),
        ellipsoid([-0.82, -0.18, -0.04], [0.1, 0.34, 0.2], -8),
        ellipsoid([0.82, -0.18, -0.04], [0.1, 0.34, 0.2], 8)),
      eyes: eyesAt(),
      eye: EYE,
      paints: [{ region: front(ellipse2(0, -0.12, 0.07, 0.05), 0.3), fill: '#FFB020', opacity: 1 }],
    },
    jelly: {
      sdf: smin(0.12,
        clipBelow(core(0.18, [1, 1.02, 1]), -0.3),
        capsule([-0.48, -0.3, 0.1], [-0.54, -0.74, 0.14], 0.13),
        capsule([-0.16, -0.3, 0.26], [-0.18, -0.84, 0.3], 0.13),
        capsule([0.16, -0.3, 0.26], [0.18, -0.84, 0.3], 0.13),
        capsule([0.48, -0.3, 0.1], [0.54, -0.74, 0.14], 0.13)),
      eyes: eyesAt(0.18),
      eye: EYE,
    },
    mushroom: {
      sdf: smin(0.08,
        clipBelow(ellipsoid([0, 0.3, 0], [0.98, 0.56, 0.86]), 0.06),
        ellipsoid([0, -0.42, 0], [0.56, 0.5, 0.52])),
      eyes: [[-0.2, -0.36], [0.2, -0.36]],
      eye: 0.86,
      paints: [{
        region: p => Math.max(Math.min(sphere([-0.4, 0.62, 0.42], 0.15)(p), sphere([0.34, 0.74, 0.36], 0.12)(p), sphere([0.02, 0.86, 0.06], 0.13)(p), sphere([0.72, 0.4, 0.38], 0.1)(p)), 0.06 - p[1]),
        fill: '#FFFFFF', opacity: 0.92,
      }],
    },

    // ---- 14 款简洁克制的 3D 造型（上一版干净比例，统一并入经典角色库） ----
    sin_pride: {
      sdf: union(
        core(-0.1, [0.96, 0.96, 0.96]),
        smin(0.05,
          roundBox([0, 0.76, 0], [0.26, 0.08, 0.18], 0.04),
          roundCone([-0.2, 0.78, 0], [-0.26, 1.04, 0], 0.07, 0.03),
          roundCone([0, 0.8, 0], [0, 1.08, 0], 0.08, 0.03),
          roundCone([0.2, 0.78, 0], [0.26, 1.04, 0], 0.07, 0.03)),
      ),
      eyes: eyesAt(-0.1),
      eye: EYE,
      paints: [{ region: p => 0.62 - p[1], fill: '#F5B82E', opacity: 1 }],
      paintAll: true,
    },
    sin_wrath: {
      sdf: smin(0.06,
        roundBox([0, -0.1, 0], [0.74, 0.7, 0.62], 0.34),
        roundCone([-0.42, 0.48, -0.02], [-0.56, 0.94, 0.02], 0.16, 0.04),
        roundCone([0.42, 0.48, -0.02], [0.56, 0.94, 0.02], 0.16, 0.04)),
      eyes: eyesAt(-0.1),
      eye: EYE,
      eyeTilt: [14, -14],
    },
    sin_envy: {
      sdf: smin(0.08,
        core(-0.08, [0.96, 0.94, 0.94]),
        roundCone([-0.44, 0.48, -0.02], [-0.58, 0.92, -0.04], 0.18, 0.05),
        roundCone([0.44, 0.48, -0.02], [0.58, 0.92, -0.04], 0.18, 0.05),
        capsule([0.62, -0.58, -0.1], [0.92, -0.26, -0.1], 0.11)),
      eyes: eyesAt(-0.08),
      eye: EYE,
      eyeTilt: [8, -8],
    },
    sin_greed: {
      sdf: smin(0.08,
        slab(poly(ngon(6, 0.88, 90, -0.04)), 0.46, 0.26),
        sphere([0, -0.34, 0.56], 0.26)),
      eyes: eyesAt(0.08, -0.02),
      eye: 0.92,
      paints: [{ region: sphere([0, -0.34, 0.56], 0.3), fill: '#FFFFFF', opacity: 0.78 }],
    },
    sin_sloth: {
      sdf: union(
        smin(0.24,
          ellipsoid([-0.06, 0.12, 0], [0.54, 0.48, 0.56]),
          ellipsoid([-0.56, -0.26, 0], [0.4, 0.38, 0.5]),
          ellipsoid([0.52, -0.22, 0], [0.42, 0.4, 0.52]),
          ellipsoid([0, -0.34, 0], [0.68, 0.3, 0.54])),
        sphere([0.56, 0.72, 0.08], 0.18),
      ),
      eyes: eyesAt(-0.1),
      eye: 0.88,
      paints: [{ region: sphere([0.56, 0.72, 0.08], 0.22), fill: '#E9D5FF', opacity: 0.85 }],
      paintAll: true,
    },
    sin_gluttony: {
      sdf: union(
        core(-0.04, [0.92, 0.96, 0.94]),
        torus([0, -0.06, 0], 1.04, 0.09, mm(rx(18), rz(-16))),
      ),
      eyes: eyesAt(0.04),
      eye: EYE,
      paints: [{ region: torus([0, -0.06, 0], 1.04, 0.12, mm(rx(18), rz(-16))), fill: '#FFFFFF', opacity: 0.52 }],
      paintAll: true,
    },
    sin_lust: {
      sdf: smin(0.08,
        slab(heart2(1.42, -0.86), 0.42, 0.18),
        ellipsoid([0.74, -0.28, 0.12], [0.16, 0.28, 0.14], -26)),
      eyes: eyesAt(0.02),
      eye: EYE,
      paints: [{ region: ellipsoid([0.74, -0.28, 0.12], [0.2, 0.32, 0.18], -26), fill: '#FFE4E6', opacity: 0.7 }],
      paintAll: true,
    },
    virtue_humility: {
      sdf: union(
        smin(0.28, sphere([0, -0.28, 0], 0.64), roundCone([0, -0.22, 0], [0, 0.72, 0], 0.48, 0.06)),
        sphere([0.36, 0.88, 0.04], 0.14),
      ),
      eyes: eyesAt(-0.18),
      eye: EYE,
      paints: [{ region: sphere([0.36, 0.88, 0.04], 0.18), fill: '#E0F2FE', opacity: 0.88 }],
      paintAll: true,
    },
    virtue_kindness: {
      sdf: smin(0.05,
        core(-0.06, [0.88, 0.9, 0.88]),
        // 左侧三羽弧形小天使翼（上扬轻盈）
        ellipsoid([-0.86, 0.22, -0.14], [0.34, 0.12, 0.09], 34),
        ellipsoid([-0.92, 0.04, -0.14], [0.28, 0.11, 0.09], 18),
        ellipsoid([-0.84, -0.12, -0.14], [0.2, 0.09, 0.09], 4),
        // 右侧三羽弧形小天使翼（对称上扬）
        ellipsoid([0.86, 0.22, -0.14], [0.34, 0.12, 0.09], -34),
        ellipsoid([0.92, 0.04, -0.14], [0.28, 0.11, 0.09], -18),
        ellipsoid([0.84, -0.12, -0.14], [0.2, 0.09, 0.09], -4)),
      eyes: eyesAt(-0.04),
      eye: EYE,
      paints: [{
        region: p => 0.68 - Math.abs(p[0]),
        fill: '#FFF7ED',
        opacity: 0.94,
      }],
      paintAll: true,
    },
    virtue_patience: {
      sdf: union(
        core(-0.12, [0.94, 0.94, 0.94]),
        torus([0, 0.86, 0], 0.46, 0.075, rx(10)),
      ),
      eyes: eyesAt(-0.12),
      eye: EYE,
      paints: [{ region: torus([0, 0.86, 0], 0.46, 0.11, rx(10)), fill: '#F8FAFC', opacity: 0.9 }],
      paintAll: true,
    },
    virtue_diligence: {
      sdf: union(
        slab(poly(ngon(6, 0.76, 90, -0.04)), 0.38, 0.22),
        torus([0, -0.04, 0], 0.92, 0.085, rx(90)),
      ),
      eyes: eyesAt(-0.02, -0.02),
      eye: 0.92,
      paints: [{ region: torus([0, -0.04, 0], 0.92, 0.11, rx(90)), fill: '#E2E8F0', opacity: 0.92 }],
      paintAll: true,
    },
    virtue_charity: {
      sdf: union(
        roundBox([0, -0.16, 0], [0.7, 0.66, 0.56], 0.3),
        slab(poly(fourStar(0.32, 0.11, 0.82)), 0.12, 0.05),
      ),
      eyes: eyesAt(-0.14),
      eye: EYE,
      paints: [{ region: p => 0.54 - p[1], fill: '#F5B82E', opacity: 1 }],
      paintAll: true,
    },
    virtue_temperance: {
      sdf: union(
        slab(poly([[0, 0.92], [0.76, 0], [0, -0.92], [-0.76, 0]]), 0.38, 0.26),
        sphere([-0.96, 0, 0], 0.14),
        sphere([0.96, 0, 0], 0.14),
      ),
      eyes: eyesAt(-0.02, -0.03),
      eye: 0.9,
      paints: [{
        region: p => Math.min(sphere([-0.96, 0, 0], 0.18)(p), sphere([0.96, 0, 0], 0.18)(p)),
        fill: '#E0F2FE',
        opacity: 0.88,
      }],
      paintAll: true,
    },
    virtue_chastity: {
      sdf: union(
        smin(0.1,
          smin(0.24, sphere([0, -0.22, 0], 0.62), roundCone([0, -0.14, 0], [0, 0.68, 0], 0.44, 0.08)),
          ellipsoid([-0.54, -0.22, 0.06], [0.24, 0.42, 0.22], 24),
          ellipsoid([0.54, -0.22, 0.06], [0.24, 0.42, 0.22], -24)),
        ellipsoid([0, 0.92, 0], [0.16, 0.08, 0.14]),
      ),
      eyes: eyesAt(-0.16, -0.02),
      eye: 0.9,
      paints: [{ region: p => 0.78 - p[1], fill: '#F5B82E', opacity: 1 }],
      paintAll: true,
    },
  }
  return {
    ...Object.fromEntries(ORDER.map(id => [id, MODELS[id]])),
    taiji: taiji(),
  }
}
