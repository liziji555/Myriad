import { capsule, clipBelow, ellipsoid, mul, roundBox, roundCone, rx, rz, mm, smin, sphere, torus } from './sdf.js'

// Myriad's own characters, built for the DS Bot avatar engine. Each one is a signed
// distance in object space (x right, y up, z toward the viewer, about two units across).
// `eyes` are [x, y] spots on the front, found by a ray along -z; `eye` scales the
// capsule. `paints` are decals: a region (negative inside) of the surface point, drawn
// in a fixed color over the body color.

// The rest view: face turned to the viewer's right, top tipped toward the viewer.
export const VIEW = Object.freeze({ yaw: 30, pitch: 14, roll: 8 })

export const ORDER = [
  'chick', 'penguin', 'fox', 'frog', 'hamster',
  'owl', 'ghost', 'jelly', 'mushroom', 'dumpling',
  'pudding', 'slime', 'seal', 'snail', 'rocket',
  'cactus', 'duck', 'tv', 'planet', 'dino',
]

const front = (region, z = 0) => p => Math.max(region(p), z - p[2])
const ellipse2 = (cx, cy, ax, ay) => p => (Math.hypot((p[0] - cx) / ax, (p[1] - cy) / ay) - 1) * Math.min(ax, ay)

// The Main Bot: a round taiji stone. The yang half is a decal; the eyes sit on the
// body-colored half so they always read, and a thin body-colored rim outlines the stone. `night` swaps the decal for dark themes.
function taiji(decal) {
  const R = 0.9
  const h = R / 2
  const yang = (p) => {
    const [x, y] = p
    const top = Math.hypot(x, y - h) - h
    const bottom = Math.hypot(x, y + h) - h
    const dot = Math.hypot(x, y + h) - 0.13
    const rim = Math.hypot(x, y) - (R - 0.07)
    return Math.max(Math.min(Math.max(x, -top), bottom), -dot, rim)
  }
  return {
    cell: 0.04,
    sdf: ellipsoid([0, 0, 0], [R, R, 0.72]),
    eyes: [[0.12, 0.44], [0.44, 0.34]],
    eye: 0.78,
    paints: [{ region: front(yang, -0.02), fill: decal, opacity: 1 }],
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
      sdf: smin(0.1,
        sphere([0, -0.1, 0], 0.78),
        ellipsoid([0.04, 0.74, -0.04], [0.09, 0.2, 0.08], -14),
        ellipsoid([-0.12, 0.68, -0.04], [0.07, 0.15, 0.07], 26),
        ellipsoid([0.74, -0.22, -0.08], [0.18, 0.3, 0.16], -32),
        ellipsoid([-0.74, -0.22, -0.08], [0.18, 0.3, 0.16], 32),
        roundCone([0, -0.16, 0.7], [0, -0.18, 0.9], 0.11, 0.03)),
      eyes: [[-0.24, 0.08], [0.24, 0.08]],
      eye: 0.8,
      paints: [{ region: sphere([0, -0.17, 0.8], 0.16), fill: '#FFB020', opacity: 1 }],
    },
    penguin: {
      sdf: smin(0.12,
        ellipsoid([0, -0.05, 0], [0.66, 0.86, 0.6]),
        ellipsoid([-0.68, -0.14, 0], [0.13, 0.4, 0.18], -18),
        ellipsoid([0.68, -0.14, 0], [0.13, 0.4, 0.18], 18),
        ellipsoid([-0.24, -0.86, 0.22], [0.2, 0.08, 0.18]),
        ellipsoid([0.24, -0.86, 0.22], [0.2, 0.08, 0.18])),
      eyes: [[-0.2, 0.4], [0.2, 0.4]],
      eye: 0.72,
      paints: [{ region: front(ellipse2(0, -0.38, 0.44, 0.46)), fill: '#FFFFFF', opacity: 0.92 }],
    },
    fox: {
      sdf: smin(0.1,
        ellipsoid([0, -0.1, 0], [0.84, 0.66, 0.64]),
        roundCone([-0.4, 0.36, -0.06], [-0.66, 1.0, -0.1], 0.25, 0.04),
        roundCone([0.4, 0.36, -0.06], [0.66, 1.0, -0.1], 0.25, 0.04),
        ellipsoid([-0.72, -0.32, 0.04], [0.3, 0.2, 0.28], -24),
        ellipsoid([0.72, -0.32, 0.04], [0.3, 0.2, 0.28], 24)),
      eyes: [[-0.26, 0.04], [0.26, 0.04]],
      eye: 0.8,
      paints: [{ region: front(ellipse2(0, -0.44, 0.5, 0.26)), fill: '#FFFFFF', opacity: 0.9 }],
    },
    frog: {
      sdf: smin(0.14,
        ellipsoid([0, -0.22, 0], [0.96, 0.58, 0.7]),
        sphere([-0.42, 0.36, 0.06], 0.3),
        sphere([0.42, 0.36, 0.06], 0.3)),
      eyes: [[-0.42, 0.4], [0.42, 0.4]],
      eye: 0.72,
    },
    hamster: {
      sdf: smin(0.18,
        ellipsoid([0, -0.12, 0], [0.86, 0.76, 0.7]),
        ellipsoid([-0.64, -0.34, 0.12], [0.34, 0.3, 0.34]),
        ellipsoid([0.64, -0.34, 0.12], [0.34, 0.3, 0.34]),
        sphere([-0.5, 0.6, -0.1], 0.17),
        sphere([0.5, 0.6, -0.1], 0.17)),
      eyes: [[-0.24, 0.12], [0.24, 0.12]],
      eye: 0.8,
    },
    owl: {
      sdf: smin(0.1,
        ellipsoid([0, -0.05, 0], [0.78, 0.88, 0.66]),
        roundCone([-0.42, 0.6, -0.04], [-0.72, 1.0, -0.08], 0.2, 0.04),
        roundCone([0.42, 0.6, -0.04], [0.72, 1.0, -0.08], 0.2, 0.04),
        ellipsoid([-0.76, -0.2, -0.04], [0.14, 0.46, 0.24], -10),
        ellipsoid([0.76, -0.2, -0.04], [0.14, 0.46, 0.24], 10)),
      eyes: [[-0.27, 0.2], [0.27, 0.2]],
      eye: 1,
    },
    ghost: {
      sdf: smin(0.12,
        capsule([0, 0.22, 0], [0, -0.42, 0], 0.68),
        sphere([-0.46, -0.9, 0], 0.22),
        sphere([0, -0.96, 0], 0.22),
        sphere([0.46, -0.9, 0], 0.22),
        ellipsoid([-0.74, -0.12, 0.08], [0.22, 0.12, 0.14], 30),
        ellipsoid([0.74, -0.12, 0.08], [0.22, 0.12, 0.14], -30)),
      eyes: [[-0.24, 0.26], [0.24, 0.26]],
      eye: 0.85,
    },
    jelly: {
      sdf: smin(0.1,
        clipBelow(ellipsoid([0, 0.06, 0], [0.88, 0.78, 0.78]), -0.06),
        capsule([-0.46, -0.1, 0.12], [-0.56, -0.86, 0.18], 0.11),
        capsule([0, -0.1, 0.22], [0.02, -0.96, 0.28], 0.11),
        capsule([0.46, -0.1, 0.12], [0.56, -0.86, 0.18], 0.11)),
      eyes: [[-0.24, 0.34], [0.24, 0.34]],
      eye: 0.8,
    },
    mushroom: {
      sdf: smin(0.06,
        clipBelow(ellipsoid([0, 0.24, 0], [1.0, 0.62, 0.9]), 0.04),
        roundCone([0, -0.82, 0], [0, 0, 0], 0.46, 0.4)),
      eyes: [[-0.17, -0.34], [0.17, -0.34]],
      eye: 0.72,
      paints: [{
        region: p => Math.max(Math.min(sphere([-0.46, 0.52, 0.48], 0.17)(p), sphere([0.18, 0.76, 0.42], 0.14)(p), sphere([0.58, 0.36, 0.52], 0.13)(p)), 0.1 - p[1]),
        fill: '#FFFFFF',
        opacity: 0.9,
      }],
    },
    dumpling: {
      sdf: smin(0.1,
        clipBelow(ellipsoid([0, -0.12, 0], [1.0, 0.7, 0.66]), -0.5),
        ...[-2, -1, 0, 1, 2].map(i => sphere([i * 0.3, 0.52 - Math.abs(i) * 0.1, 0], 0.15))),
      eyes: [[-0.24, -0.06], [0.24, -0.06]],
      eye: 0.8,
    },
    pudding: {
      sdf: smin(0.08,
        roundCone([0, -0.62, 0], [0, 0.3, 0], 0.78, 0.6),
        ellipsoid([0, 0.4, 0], [0.62, 0.17, 0.62]),
        sphere([0.1, 0.76, 0], 0.17)),
      eyes: [[-0.22, -0.14], [0.22, -0.14]],
      eye: 0.8,
      paints: [{ region: p => 0.3 - p[1], fill: '#6B3A1E', opacity: 0.85 }],
    },
    slime: {
      sdf: smin(0.25,
        ellipsoid([0, -0.46, 0], [0.98, 0.42, 0.8]),
        sphere([0.05, 0.04, 0], 0.6),
        sphere([0.26, 0.56, -0.04], 0.2)),
      eyes: [[-0.2, -0.02], [0.22, -0.02]],
      eye: 0.85,
    },
    seal: {
      sdf: smin(0.15,
        ellipsoid([0, -0.26, 0], [0.95, 0.52, 0.58], -6),
        sphere([0.36, 0.22, 0.04], 0.5),
        ellipsoid([-0.96, -0.5, 0], [0.28, 0.12, 0.2], 22),
        ellipsoid([0.16, -0.66, 0.4], [0.24, 0.1, 0.14], -28)),
      eyes: [[0.18, 0.3], [0.52, 0.28]],
      eye: 0.72,
    },
    snail: {
      cell: 0.035,
      sdf: smin(0.08,
        sphere([-0.26, 0.16, -0.1], 0.62),
        capsule([-0.92, -0.62, 0.08], [0.72, -0.58, 0.08], 0.22),
        capsule([0.66, -0.58, 0.08], [0.76, 0.12, 0.08], 0.24),
        capsule([0.66, 0.2, 0.08], [0.54, 0.6, 0.08], 0.05),
        capsule([0.86, 0.2, 0.08], [0.98, 0.56, 0.08], 0.05)),
      eyes: [[0.66, -0.06], [0.86, -0.06]],
      eye: 0.55,
      paints: [{ region: front(p => Math.abs(Math.hypot(p[0] + 0.26, p[1] - 0.16) - 0.3) - 0.06), fill: '#000000', opacity: 0.2 }],
    },
    rocket: {
      sdf: smin(0.08,
        capsule([0, -0.46, 0], [0, 0.32, 0], 0.48),
        roundCone([0, 0.32, 0], [0, 0.96, 0], 0.48, 0.06),
        roundCone([-0.44, -0.54, 0], [-0.78, -0.96, 0], 0.18, 0.07),
        roundCone([0.44, -0.54, 0], [0.78, -0.96, 0], 0.18, 0.07)),
      eyes: [[-0.16, 0.06], [0.16, 0.06]],
      eye: 0.75,
      paints: [{ region: p => 0.6 - p[1], fill: '#FFFFFF', opacity: 0.88 }],
    },
    cactus: {
      sdf: smin(0.08,
        capsule([0, -0.82, 0], [0, 0.6, 0], 0.42),
        capsule([-0.36, -0.12, 0], [-0.72, -0.12, 0], 0.17),
        capsule([-0.72, -0.12, 0], [-0.72, 0.32, 0], 0.17),
        capsule([0.36, 0.08, 0], [0.72, 0.08, 0], 0.17),
        capsule([0.72, 0.08, 0], [0.72, 0.52, 0], 0.17),
        sphere([0.06, 1.0, 0], 0.13)),
      eyes: [[-0.16, 0.2], [0.16, 0.2]],
      eye: 0.72,
      paints: [{ region: sphere([0.06, 1.0, 0], 0.17), fill: '#FF5EB1', opacity: 1 }],
    },
    duck: {
      sdf: smin(0.12,
        ellipsoid([-0.06, -0.36, 0], [0.92, 0.54, 0.68]),
        sphere([0.24, 0.36, 0], 0.46),
        roundCone([-0.74, -0.26, 0], [-1.06, 0.06, 0], 0.2, 0.06),
        ellipsoid([0.5, 0.26, 0.4], [0.24, 0.09, 0.2])),
      eyes: [[0.1, 0.48], [0.4, 0.46]],
      eye: 0.62,
      paints: [{ region: ellipsoid([0.5, 0.26, 0.4], [0.3, 0.14, 0.26]), fill: '#FF9F1C', opacity: 1 }],
    },
    tv: {
      cell: 0.035,
      sdf: smin(0.06,
        roundBox([0, -0.1, 0], [0.9, 0.66, 0.44], 0.24),
        capsule([-0.1, 0.5, 0], [-0.46, 1.0, 0], 0.05),
        capsule([0.1, 0.5, 0], [0.46, 1.0, 0], 0.05),
        sphere([-0.46, 1.0, 0], 0.09),
        sphere([0.46, 1.0, 0], 0.09),
        capsule([-0.5, -0.74, 0], [-0.6, -0.98, 0], 0.07),
        capsule([0.5, -0.74, 0], [0.6, -0.98, 0], 0.07)),
      eyes: [[-0.24, -0.06], [0.24, -0.06]],
      eye: 0.8,
      paints: [{ region: p => Math.max(Math.abs(p[0]) - 0.62, Math.abs(p[1] + 0.1) - 0.4, 0.3 - p[2]), fill: '#000000', opacity: 0.18 }],
    },
    planet: {
      cell: 0.035,
      sdf: smin(0.04,
        sphere([0, 0, 0], 0.68),
        tilted(1.02, 0.06, 74, -12)),
      eyes: [[-0.22, 0.22], [0.22, 0.22]],
      eye: 0.8,
    },
    dino: {
      sdf: smin(0.1,
        ellipsoid([0, -0.2, 0], [0.8, 0.66, 0.62]),
        roundCone([-0.32, 0.38, -0.12], [-0.4, 0.7, -0.12], 0.14, 0.03),
        roundCone([0.02, 0.44, -0.12], [0, 0.8, -0.12], 0.15, 0.03),
        roundCone([0.34, 0.36, -0.12], [0.42, 0.68, -0.12], 0.13, 0.03),
        roundCone([-0.64, -0.46, 0], [-1.08, -0.72, 0], 0.26, 0.06)),
      eyes: [[-0.18, 0], [0.24, 0]],
      eye: 0.8,
    },
  }
  return {
    ...Object.fromEntries(ORDER.map(id => [id, MODELS[id]])),
    taiji: taiji('#FFFFFF'),
    taijiNight: taiji('#141414'),
  }
}
