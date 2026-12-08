import { capsule, clipBelow, ellipsoid, mul, roundBox, roundCone, rx, ry, rz, mm, smin, sphere, torus } from './sdf.js'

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
  'chick', 'penguin', 'fox', 'frog', 'hamster',
  'owl', 'ghost', 'jelly', 'mushroom', 'dumpling',
  'pudding', 'slime', 'seal', 'snail', 'rocket',
  'cactus', 'duck', 'tv', 'planet', 'dino',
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
  return {
    cell: 0.035,
    sdf: sphere([0, 0, 0], R),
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

const tilted = (R, r, ax, az) => {
  const m = mm(rz(az), rx(ax))
  const ring = torus([0, 0, 0], R, r)
  return p => ring(mul(m, p))
}

export function createModels() {
  const MODELS = {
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
    penguin: {
      sdf: smin(0.1,
        core(0.02, [0.96, 1.04, 1]),
        ellipsoid([-0.8, -0.18, 0], [0.1, 0.28, 0.14], -16),
        ellipsoid([0.8, -0.18, 0], [0.1, 0.28, 0.14], 16),
        ellipsoid([-0.24, -0.8, 0.2], [0.16, 0.06, 0.14]),
        ellipsoid([0.24, -0.8, 0.2], [0.16, 0.06, 0.14])),
      eyes: eyesAt(),
      eye: EYE,
      paints: [{ region: front(ellipse2(0, -0.12, 0.56, 0.6)), fill: '#FFFFFF', opacity: 0.94 }],
    },
    fox: {
      sdf: smin(0.08,
        core(),
        roundCone([-0.44, 0.42, -0.08], [-0.6, 0.86, -0.12], 0.2, 0.05),
        roundCone([0.44, 0.42, -0.08], [0.6, 0.86, -0.12], 0.2, 0.05)),
      eyes: eyesAt(),
      eye: EYE,
      paints: [{ region: front(ellipse2(0, -0.42, 0.46, 0.24)), fill: '#FFFFFF', opacity: 0.9 }],
    },
    frog: {
      sdf: smin(0.16,
        core(-0.04, [1.06, 0.9, 1]),
        sphere([-0.34, 0.5, 0.06], 0.26),
        sphere([0.34, 0.5, 0.06], 0.26)),
      eyes: [[-0.34, 0.52], [0.34, 0.52]],
      eye: 0.86,
      paints: [{ region: front(ellipse2(0, -0.3, 0.3, 0.06), 0.3), fill: '#000000', opacity: 0.22 }],
    },
    hamster: {
      sdf: smin(0.1,
        core(),
        sphere([-0.52, 0.58, -0.12], 0.16),
        sphere([0.52, 0.58, -0.12], 0.16)),
      eyes: eyesAt(),
      eye: EYE,
      paints: [
        { region: front(ellipse2(0, -0.36, 0.4, 0.26)), fill: '#FFFFFF', opacity: 0.85 },
        { region: front(p => Math.min(ellipse2(-0.5, -0.12, 0.12, 0.08)(p), ellipse2(0.5, -0.12, 0.12, 0.08)(p)), 0.2), fill: '#FF5E8A', opacity: 0.45 },
      ],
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
    dumpling: {
      sdf: smin(0.1,
        core(-0.06, [1.06, 0.86, 1]),
        ellipsoid([0, 0.52, -0.04], [0.16, 0.12, 0.14])),
      eyes: eyesAt(-0.08),
      eye: EYE,
      paints: [{ region: front(p => Math.min(ellipse2(-0.56, -0.28, 0.12, 0.08)(p), ellipse2(0.56, -0.28, 0.12, 0.08)(p)), 0.2), fill: '#FF5E8A', opacity: 0.4 }],
    },
    pudding: {
      sdf: smin(0.06,
        roundCone([0, -0.44, 0], [0, 0.12, 0], 0.86, 0.68),
        sphere([0.04, 0.84, 0], 0.13)),
      eyes: eyesAt(-0.16),
      eye: EYE,
      paints: [
        { region: p => 0.42 - p[1] - 0.07 * Math.max(0, Math.sin(p[0] * 7 + 1)), fill: '#5A3418', opacity: 0.72 },
        { region: sphere([0.04, 0.84, 0], 0.16), fill: '#FF3E51', opacity: 1 },
      ],
    },
    slime: {
      sdf: smin(0.2,
        ellipsoid([0, -0.3, 0], [0.92, 0.5, 0.78]),
        roundCone([0, -0.2, 0], [-0.06, 0.62, 0], 0.58, 0.1)),
      eyes: eyesAt(-0.16),
      eye: EYE,
      paints: [{ region: sphere([-0.36, 0.2, 0.52], 0.12), fill: '#FFFFFF', opacity: 0.6 }],
    },
    seal: {
      sdf: smin(0.12,
        core(-0.04, [1.04, 0.92, 1]),
        ellipsoid([-0.82, -0.3, 0.06], [0.1, 0.26, 0.14], 30),
        ellipsoid([0.82, -0.3, 0.06], [0.1, 0.26, 0.14], -30)),
      eyes: eyesAt(0.04),
      eye: EYE,
      paints: [
        { region: front(ellipse2(0, -0.22, 0.22, 0.13), 0.3), fill: '#FFFFFF', opacity: 0.8 },
        { region: front(ellipse2(0, -0.14, 0.07, 0.045), 0.4), fill: '#14171F', opacity: 1 },
      ],
    },
    snail: {
      sdf: smin(0.08,
        core(-0.12, [1, 0.86, 1]),
        sphere([-0.46, 0.2, -0.38], 0.56),
        capsule([0.14, 0.5, 0.1], [0.2, 0.84, 0.12], 0.045),
        capsule([0.42, 0.46, 0.08], [0.52, 0.8, 0.1], 0.045),
        sphere([0.2, 0.86, 0.12], 0.08),
        sphere([0.52, 0.82, 0.1], 0.08)),
      eyes: eyesAt(-0.06),
      eye: EYE,
      paints: [{ region: p => Math.max(Math.abs(Math.hypot(p[1] - 0.2, p[2] + 0.38) - 0.36) - 0.05, -p[0] - 0.4), fill: '#000000', opacity: 0.18 }],
    },
    rocket: {
      sdf: smin(0.08,
        ellipsoid([0, -0.06, 0], [0.7, 0.84, 0.66]),
        roundCone([0, 0.5, 0], [0, 0.98, 0], 0.4, 0.07),
        ellipsoid([-0.68, -0.6, 0], [0.18, 0.3, 0.1], 26),
        ellipsoid([0.68, -0.6, 0], [0.18, 0.3, 0.1], -26)),
      eyes: eyesAt(-0.04, -0.02),
      eye: EYE,
      paints: [{ region: p => 0.62 - p[1], fill: '#FFFFFF', opacity: 0.88 }],
    },
    cactus: {
      sdf: smin(0.1,
        core(0, [0.92, 1.02, 0.96]),
        capsule([-0.74, -0.06, 0], [-0.86, 0.3, 0], 0.15),
        capsule([0.74, -0.18, 0], [0.88, 0.12, 0], 0.15),
        sphere([0.1, 0.74, 0], 0.12)),
      eyes: eyesAt(),
      eye: EYE,
      paints: [{ region: sphere([0.1, 0.78, 0], 0.15), fill: '#FF5EB1', opacity: 1 }],
    },
    duck: {
      sdf: smin(0.08,
        core(),
        ellipsoid([0.02, -0.14, 0.7], [0.26, 0.08, 0.2]),
        ellipsoid([0.04, 0.72, -0.04], [0.06, 0.14, 0.05], -12)),
      eyes: eyesAt(0.04),
      eye: EYE,
      paints: [{ region: ellipsoid([0.02, -0.14, 0.7], [0.3, 0.12, 0.25]), fill: '#FF9F1C', opacity: 1 }],
    },
    tv: {
      cell: 0.035,
      sdf: smin(0.06,
        roundBox([0, -0.08, 0], [0.84, 0.66, 0.56], 0.34),
        capsule([-0.12, 0.5, 0], [-0.36, 0.86, 0], 0.04),
        capsule([0.12, 0.5, 0], [0.36, 0.86, 0], 0.04),
        sphere([-0.36, 0.88, 0], 0.08),
        sphere([0.36, 0.88, 0], 0.08)),
      eyes: eyesAt(-0.04),
      eye: EYE,
      paints: [{ region: p => Math.max(Math.abs(p[0]) - 0.6, Math.abs(p[1] + 0.06) - 0.42, 0.3 - p[2]), fill: '#000000', opacity: 0.16 }],
    },
    planet: {
      cell: 0.035,
      sdf: smin(0.04,
        sphere([0, 0, 0], 0.72),
        tilted(1.0, 0.05, 76, -14)),
      eyes: eyesAt(0.08, -0.02),
      eye: EYE,
    },
    dino: {
      sdf: smin(0.08,
        core(),
        roundCone([-0.04, 0.58, -0.34], [-0.08, 0.76, -0.4], 0.1, 0.03),
        roundCone([-0.4, 0.44, -0.4], [-0.5, 0.6, -0.48], 0.09, 0.03),
        roundCone([-0.68, 0.18, -0.36], [-0.82, 0.3, -0.42], 0.08, 0.03),
        roundCone([-0.7, -0.4, -0.1], [-1.0, -0.6, -0.14], 0.2, 0.06)),
      eyes: eyesAt(),
      eye: EYE,
      paints: [{ region: front(ellipse2(0, -0.4, 0.4, 0.24)), fill: '#FFFFFF', opacity: 0.4 }],
    },
  }
  return {
    ...Object.fromEntries(ORDER.map(id => [id, MODELS[id]])),
    taiji: taiji(),
  }
}
