// 一次性 PWA 图标生成脚本：不依赖任何图像库，手写 RGBA PNG 编码（node:zlib 压缩）。
// 造型：圆角渐变底（#8684eb → #6763c4）+ 白色云朵（3 个圆 + 1 个圆角矩形 SDF 并集）。
// 用法：node scripts/gen-icons.mjs
import { deflateSync } from 'node:zlib'
import { mkdirSync, writeFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const outDir = resolve(here, '../public')

// ---------- CRC32 ----------
const CRC_TABLE = (() => {
  const t = new Int32Array(256)
  for (let n = 0; n < 256; n++) {
    let c = n
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1
    t[n] = c
  }
  return t
})()

function crc32(buf) {
  let c = ~0
  for (const b of buf) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8)
  return ~c >>> 0
}

// ---------- PNG 编码 ----------
function chunk(type, data) {
  const len = Buffer.alloc(4)
  len.writeUInt32BE(data.length)
  const t = Buffer.from(type, 'ascii')
  const crc = Buffer.alloc(4)
  crc.writeUInt32BE(crc32(Buffer.concat([t, data])))
  return Buffer.concat([len, t, data, crc])
}

function encodePng(width, height, rgba) {
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(width, 0)
  ihdr.writeUInt32BE(height, 4)
  ihdr[8] = 8 // bit depth
  ihdr[9] = 6 // color type: RGBA
  const stride = width * 4
  const raw = Buffer.alloc((stride + 1) * height)
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0 // filter: None
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride)
  }
  return Buffer.concat([
    sig,
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ])
}

// ---------- SDF ----------
const sdCircle = (px, py, cx, cy, r) => Math.hypot(px - cx, py - cy) - r

function sdRoundRect(px, py, cx, cy, hx, hy, r) {
  const qx = Math.abs(px - cx) - hx + r
  const qy = Math.abs(py - cy) - hy + r
  const ox = Math.max(qx, 0)
  const oy = Math.max(qy, 0)
  return Math.min(Math.max(qx, qy), 0) + Math.hypot(ox, oy) - r
}

/** 云朵 SDF（单位坐标空间 [-1,1]），返回单位空间有向距离 */
function sdCloud(x, y) {
  return Math.min(
    sdCircle(x, y, -0.03, -0.1, 0.28),
    sdCircle(x, y, -0.33, 0.06, 0.19),
    sdCircle(x, y, 0.33, 0.08, 0.21),
    sdRoundRect(x, y, 0, 0.16, 0.38, 0.12, 0.12),
  )
}

const clamp01 = (v) => Math.max(0, Math.min(1, v))

function render(size, { maskable = false } = {}) {
  const px = Buffer.alloc(size * size * 4)
  const half = size / 2
  const radius = maskable ? 0 : Math.round(size * 0.225)
  const rr = radius / half
  const cloudScale = maskable ? 0.62 : 0.76
  const c1 = [0x86, 0x84, 0xeb] // #8684eb
  const c2 = [0x67, 0x63, 0xc4] // #6763c4

  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const ux = (x + 0.5) / half - 1
      const uy = (y + 0.5) / half - 1

      // 背景圆角矩形（maskable 全出血）
      const bgDist = sdRoundRect(ux, uy, 0, 0, 1 - rr, 1 - rr, rr)
      const bgCov = clamp01(0.5 - bgDist * half)

      // 对角渐变
      const t = clamp01((ux + uy + 2) / 4)
      let r = c1[0] + (c2[0] - c1[0]) * t
      let g = c1[1] + (c2[1] - c1[1]) * t
      let b = c1[2] + (c2[2] - c1[2]) * t

      // 顶部轻微高光
      const gloss = clamp01(1 - (uy + 1)) * 0.1
      r = Math.min(255, r + 255 * gloss)
      g = Math.min(255, g + 255 * gloss)
      b = Math.min(255, b + 255 * gloss)

      // 白色云朵（SDF 并集，1px 抗锯齿）
      const cloudDist = sdCloud(ux / cloudScale, uy / cloudScale) * cloudScale * half
      const cloudCov = clamp01(0.5 - cloudDist)
      r = r + (255 - r) * cloudCov
      g = g + (255 - g) * cloudCov
      b = b + (255 - b) * cloudCov

      const i = (y * size + x) * 4
      px[i] = Math.round(r)
      px[i + 1] = Math.round(g)
      px[i + 2] = Math.round(b)
      px[i + 3] = Math.round(bgCov * 255)
    }
  }
  return encodePng(size, size, px)
}

mkdirSync(outDir, { recursive: true })
const outputs = [
  ['pwa-192x192.png', render(192)],
  ['pwa-512x512.png', render(512)],
  ['maskable-512x512.png', render(512, { maskable: true })],
]
for (const [name, buf] of outputs) {
  writeFileSync(resolve(outDir, name), buf)
  console.log(`written ${name} (${buf.length} bytes)`)
}
