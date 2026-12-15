// 渲染 Cirrus 图标全套资源：favicon 母版 / PWA / maskable / 托盘 / 多尺寸 ICO。
// 图标的 SVG 路径都在本文件内维护：大尺寸母版（PWA）与小尺寸优化版（favicon / 托盘 / ICO 的小号），改 logo 后重跑本脚本即可。
//
// 用法（在 frontend/ 下）：
//   node scripts/render-icons.mjs              # 产出全部图标资源（含 16px@1x 五条程序化验收，不通过不写盘）
//   node scripts/render-icons.mjs --check=1    # 渲染后拼对照图：logo/check-16.png（16px 小尺寸一行）+ check-1.png（全尺寸）
//   node scripts/render-icons.mjs --analyze    # 量参考图：外接框 / 扫描线游程 / 取色
//
// 说明：全程只读本地文件、只写仓库内指定产物与 Temp 下的构建目录，
// 不访问任何网络服务；无头浏览器使用全新临时 profile。
import puppeteer from 'puppeteer-core'
import { existsSync, mkdirSync, writeFileSync, copyFileSync, mkdtempSync, rmSync, readFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

// ---------- 路径 ----------
const HERE = path.dirname(fileURLToPath(import.meta.url))
const PUBLIC = path.resolve(HERE, '../public') // frontend/public
const TRAY_DIR = path.resolve(HERE, '../../crates/cirrus/assets') // 托盘图标 / ICO
const REF_PNG = 'C:/Users/user/AppData/Local/Temp/opencode/logo/a-2.png' // 参考图（只读）
const REF_NATIVE = 2048 // 参考图原始边长（对照图缩放用）
const CHECK_DIR = 'C:/Users/user/AppData/Local/Temp/opencode/logo' // 对照图输出
const CHECK16_DIR = path.resolve(HERE, '../../logo') // 16px 小尺寸对照图（仓库 logo/ 目录）
const BUILD_DIR = 'C:/Users/user/AppData/Local/Temp/opencode/icons-build' // 中间 PNG

// ---------- 找本机 Chrome / Edge（写法同 diag-ui.mjs）----------
const CHROME_PATHS = [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
]
const executablePath = process.env.CHROME_PATH ?? CHROME_PATHS.find((p) => existsSync(p))
if (!executablePath) throw new Error('找不到 Chrome / Edge，请设 CHROME_PATH')

// ---------- 品牌色（参考图 5×5 网格取样：左 #6D4DD3 → 中 #5A8CDA → 右 #55A7E5，横向渐变）----------
const PURPLE = '#6d47d3' // 紫（左端取样，微调后在品牌主色 #6865c6 同一色系）
const MID = '#5b8edb' // 过渡（中段取样）
const BLUE = '#54a6e4' // 蓝（右端取样，微调后贴近强调色 #4f8cc9 一档）

// ---------- 母版 SVG（viewBox 0 0 64 64，C 主体约占 84%，四周留光学边距）----------
// 渐变用 userSpaceOnUse：多条子路径共享同一渐变场，拼接 / 融合处颜色连续。
const gradDef = (id = 'g', p = PURPLE, m = MID, b = BLUE) =>
  `<linearGradient id="${id}" gradientUnits="userSpaceOnUse" x1="6" y1="34" x2="58" y2="30">` +
  `<stop offset="0" stop-color="${p}"/><stop offset="0.52" stop-color="${m}"/><stop offset="1" stop-color="${b}"/></linearGradient>`

// 背脊（新月 + 浪尾尖）：顶尖 → 缝左壁下行 → 发卡弯底 → 尾上缘 → 尾尖 → 外下缘 → 最左点 → 外缘回顶尖
const D_SPINE = [
  'M 11.6 17.4',
  'C 11.0 20.3 10.4 26.0 12.5 31.5', // 缝左壁下行（向左微鼓）
  'C 13.3 33.3 14.4 34.3 15.5 34.6', // 收进发卡弯底（在此与卷融合）
  'C 17.9 36.5 21.4 39.1 25.4 41.2', // 尾上缘右下行至尾尖
  'C 23.0 43.5 18.2 45.4 14.5 45.1', // 尾尖沿外下缘回扫至最低点
  'C 11.0 44.8 6.0 40.0 5.1 33.4', // 最低点到最左点（C 背脊鼓点）
  'C 4.5 26.8 7.5 19.6 11.6 17.4', // 外缘上行回到顶尖
  'Z',
].join(' ')

// 上臂 + 内卷浪头：上尖角 → 上缘垂点 → 浪峰 → 左肩下滑 → 左梢 → 卷左壁下潜 →
// 发卡弯底 → 卷腹右缘 → 卷尖 → 折缝回顶点 → 臂底（局部峰→下垂）→ 凹弧收回上尖角
const D_ARM = [
  'M 50.2 13.2',
  'C 49.0 14.0 45.6 17.0 43.4 17.0', // 上尖角沿上缘到垂点（加深）
  'C 40.0 16.2 34.8 9.8 27.7 9.4', // 爬升至浪峰（宽圆顶）
  'C 21.3 9.8 18.0 11.4 15.0 15.0', // 浪峰左肩下滑
  'C 13.9 16.7 12.4 18.2 11.9 20.5', // 左梢收细
  'C 11.8 25.0 13.5 31.5 15.6 34.4', // 卷左壁下潜（微左鼓）
  'C 15.9 34.9 16.1 34.8 16.4 34.4', // 发卡弯底过渡（与背脊融合）
  'C 16.0 30.5 17.2 26.8 19.5 25.0', // 卷腹下段（嘴部西壁）
  'C 23.2 23.0 26.8 21.1 29.4 20.2', // 卷腹上段扬至卷尖（长尖）
  'C 25.2 18.9 20.5 19.0 17.4 20.6', // 卷尖沿折缝回到缝顶点
  'C 19.5 19.6 21.0 18.0 23.2 17.6', // 缝顶点到臂底局部峰
  'C 27.2 18.1 33.8 23.2 39.5 25.2', // 臂底下垂至最低（加深）
  'C 44.2 25.1 48.4 18.0 50.2 13.2', // 凹弧收拢回上尖角（针尖）
  'Z',
].join(' ')

// 底部浪尾（独立一块，与背脊间留白缝）：根尖 → 上缘长升至浪峰 → 缓降 → 梢前浅凹 →
// 右下尖角 → 下缘（浅槽→隆起→最低点）→ 收回根尖
const D_BOTTOM = [
  'M 9.5 45.9',
  'C 12.5 46.9 16.0 46.6 20.5 45.5', // 根尖小凹
  'C 27.5 43.6 34.5 36.2 42.0 33.8', // 上缘长升至浪峰（凹面向上）
  'C 46.0 34.8 50.0 39.5 52.7 41.3', // 浪峰缓降
  'C 54.5 42.3 56.8 42.3 58.8 41.3', // 梢前浅凹回扬到尾尖
  'C 56.2 43.8 54.0 46.2 51.2 46.7', // 尾尖下缘到浅槽
  'C 48.5 47.0 46.0 46.2 43.5 45.6', // 浅槽到下缘隆起
  'C 40.0 46.0 31.0 52.0 25.1 54.5', // 隆起滑到最低点（鼓腹）
  'C 20.0 54.3 13.0 50.0 9.5 45.9', // 最低点收回根尖
  'Z',
].join(' ')

// 托盘 / 小尺寸版：笔画加粗、白缝加宽、去掉折缝细线、浪头卷曲简化（16px 仍可辨认）
const D_SPINE_TRAY = [
  'M 11.6 17.4',
  'C 11.0 20.3 10.4 26.0 12.5 31.5', // 缝左壁下行
  'C 13.3 33.3 14.4 34.3 15.5 34.6', // 发卡弯底
  'C 17.9 36.5 21.4 39.1 25.2 41.0', // 尾上缘至尾尖
  'C 22.9 43.4 18.2 45.4 14.5 45.1', // 外下缘回最低点
  'C 11.0 44.8 6.0 40.0 5.1 33.4', // 至最左点
  'C 4.5 26.8 7.5 19.6 11.6 17.4', // 外缘回顶尖
  'Z',
].join(' ')

const D_ARM_TRAY = [
  'M 50.2 13.2',
  'C 49.0 14.2 45.4 16.6 43.2 16.6', // 上尖角沿上缘到垂点
  'C 40.0 16.0 34.5 9.8 27.7 9.4', // 浪峰（宽圆顶）
  'C 21.5 9.8 18.0 11.4 15.0 15.0', // 左肩下滑
  'C 13.8 16.8 12.6 18.5 12.5 21.2', // 左梢收细
  'C 12.3 25.8 14.1 32.0 16.1 34.8', // 卷左壁下潜（缝加宽）
  'C 16.4 35.2 16.6 35.1 16.9 34.6', // 发卡弯底过渡
  'C 16.4 30.4 17.9 26.8 20.5 25.0', // 卷腹下段
  'C 23.6 22.6 26.8 22.0 29.0 21.6', // 卷腹上段扬至卷尖
  'C 32.0 21.0 36.0 23.8 39.5 26.0', // 卷尖顺势接入臂底（去掉折缝）
  'C 44.2 25.6 48.0 18.5 50.2 13.2', // 凹弧收回上尖角
  'Z',
].join(' ')

const D_BOTTOM_TRAY = [
  'M 9.3 46.3',
  'C 12.3 47.3 16.0 47.0 20.5 45.9', // 根尖小凹
  'C 27.5 44.0 35.0 37.0 42.0 33.4', // 上缘长升至浪峰（加厚）
  'C 46.0 34.4 50.0 39.5 52.7 41.3', // 浪峰缓降
  'C 54.5 42.3 56.8 42.3 58.8 41.3', // 梢前浅凹回扬到尾尖
  'C 56.2 43.8 54.0 46.2 51.2 46.7', // 尾尖下缘到浅槽
  'C 48.5 47.0 46.0 46.2 43.5 45.6', // 浅槽到下缘隆起
  'C 40.0 46.6 31.0 55.6 25.1 58.5', // 隆起滑到最低点（鼓腹加深：16px 外接框需 13 行高，54.8→58.5）
  'C 20.0 58.3 13.0 51.0 9.3 46.3', // 最低点收回根尖
  'Z',
].join(' ')

// 母版：背脊 + 底部浪尾并作第一条 path（两条互不连通的子路径），上臂 + 卷作第二条
const svgMaster = () =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs>${gradDef()}</defs>` +
  `<path d="${D_SPINE} ${D_BOTTOM}" fill="url(#g)"/><path d="${D_ARM}" fill="url(#g)"/></svg>`

/** favicon：与托盘同一套几何，渐变 id 换回 `g`。
 * 注意必须 replaceAll：url(#gt) 在两条 path 上各出现一次，
 * String.replace 只换第一处会让第二条 path 引用不存在的渐变、整条上臂渲染不出来。 */
const svgFavicon = () =>
  `<!-- Cirrus：紫→蓝渐变的波涛卷成 C；小尺寸优化版。重跑 frontend/scripts/render-icons.mjs 可再生成其余尺寸 -->
` + svgTray().replaceAll('url(#gt)', 'url(#g)').replaceAll('id="gt"', 'id="g"')

const svgTray = () =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs>${gradDef('gt')}</defs>` +
  `<path d="${D_SPINE_TRAY} ${D_BOTTOM_TRAY}" fill="url(#gt)"/><path d="${D_ARM_TRAY}" fill="url(#gt)"/></svg>`


// maskable 两版：浅紫白底 + 渐变 C；品牌紫满幅底 + 白 C。
// 主体落在中心直径 80% 安全区：C 外接框对角线 ≤ 0.8×512。
const MASKABLE_BG_LIGHT = '#f3f2ff'
const MASKABLE_BG_BRAND = '#6865c6'
const MASKABLE_SIZE = 368 // C 对角线约 71.5/64 → 368px 时对角线 ≈ 409px ≤ 409.6
// 定稿：浅紫白底 + 渐变 C。圆形遮罩下两版对比（check-*.png）：品牌紫底白 C 醒目但丢掉了
// 紫→蓝渐变这一标志特征，且大紫圆在浅色桌面 / 任务栏旁过重；浅底版保留渐变、与玻璃浅色 UI 同调。
const MASKABLE_CHOICE = 'light'

// ---------- 渲染工具 ----------
async function shootSvg(page, svg, size, outPath) {
  await page.setViewport({ width: size, height: size, deviceScaleFactor: 1 })
  await page.setContent(
    `<!doctype html><meta charset="utf-8"><style>html,body{margin:0;padding:0;background:transparent}svg{display:block}</style>` +
      svg.replace('<svg ', `<svg width="${size}" height="${size}" `),
  )
  await page.screenshot({ path: outPath, omitBackground: true })
}

// maskable：页面铺满幅背景色，SVG 居中缩小到安全区
async function shootMaskable(page, { bg, fill }, size, outPath) {
  await page.setViewport({ width: size, height: size, deviceScaleFactor: 1 })
  const inner = (fill === 'url(#g)' ? svgMaster() : svgWhite())
    .replace('<svg ', `<svg width="${MASKABLE_SIZE}" height="${MASKABLE_SIZE}" `)
  await page.setContent(
    `<!doctype html><meta charset="utf-8"><style>html,body{margin:0;padding:0}body{background:${bg};width:${size}px;height:${size}px}` +
      `display:flex;align-items:center;justify-content:center}svg{display:block}</style>` + inner,
  )
  await page.screenshot({ path: outPath, omitBackground: false })
}

// 白色 C（maskable 品牌紫底用）
const svgWhite = () =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">` +
  `<path d="${D_SPINE} ${D_BOTTOM}" fill="#fff"/><path d="${D_ARM}" fill="#fff"/></svg>`

// ---------- ICO 组装（ICONDIR + ICONDIRENTRY×N + PNG 数据）----------
function buildIco(items /* [{size, buf}] */) {
  const head = Buffer.alloc(6)
  head.writeUInt16LE(0, 0) // 保留域
  head.writeUInt16LE(1, 2) // 类型：图标
  head.writeUInt16LE(items.length, 4)
  const entries = Buffer.alloc(16 * items.length)
  let offset = 6 + 16 * items.length
  items.forEach((it, i) => {
    const e = entries.subarray(i * 16, i * 16 + 16)
    e.writeUInt8(it.size >= 256 ? 0 : it.size, 0) // 宽（256 记 0）
    e.writeUInt8(it.size >= 256 ? 0 : it.size, 1) // 高
    e.writeUInt8(0, 2) // 调色板数
    e.writeUInt8(0, 3) // 保留
    e.writeUInt16LE(1, 4) // 色平面
    e.writeUInt16LE(32, 6) // 位深
    e.writeUInt32LE(it.buf.length, 8)
    e.writeUInt32LE(offset, 12)
    offset += it.buf.length
  })
  return Buffer.concat([head, entries, ...items.map((it) => it.buf)])
}

// ---------- 主流程 ----------
async function main() {
  const argv = process.argv.slice(2)
  mkdirSync(BUILD_DIR, { recursive: true })
  mkdirSync(CHECK_DIR, { recursive: true })
  const profile = mkdtempSync(path.join(tmpdir(), 'cirrus-icons-profile-'))
  const browser = await puppeteer.launch({
    executablePath,
    headless: true,
    args: ['--no-sandbox', '--disable-gpu', '--no-first-run', `--user-data-dir=${profile}`],
  })
  try {
    if (argv.includes('--analyze')) return await analyze(browser)
    await renderAll(browser)
    const checkArg = argv.find((a) => a.startsWith('--check'))
    if (checkArg) {
      await composeCheck16(browser)
      await composeCheck(browser, checkArg.split('=')[1] ?? '0')
    }
  } finally {
    await browser.close()
    try {
      rmSync(profile, { recursive: true, force: true })
    } catch {
      /* 临时 profile 删不掉就算了 */
    }
  }
}

async function renderAll(browser) {
  const page = await browser.newPage()

  // 小尺寸版各尺寸（favicon 几何）：16px@1x 是验收对象，32px 供托盘 / ICO，20/24 供对照图
  const s16 = path.join(BUILD_DIR, 's16-16.png')
  const s32 = path.join(BUILD_DIR, 's16-32.png')
  await shootSvg(page, svgTray(), 16, s16)
  await shootSvg(page, svgTray(), 20, path.join(BUILD_DIR, 's16-20.png'))
  await shootSvg(page, svgTray(), 24, path.join(BUILD_DIR, 's16-24.png'))
  await shootSvg(page, svgTray(), 32, s32)

  // 程序化验收（16px@1x）：不通过则不写任何产物，退出码非零
  const rep = await check16(page, s16)
  for (const l of rep.lines) console.log(l)
  if (!rep.ok) {
    console.error('16px 验收未通过：' + rep.fails.join('；') + ' —— 已跳过全部产物写盘')
    process.exitCode = 1
    await page.close()
    return
  }

  // favicon.svg：标签页里实际显示为 16px，用小尺寸优化版几何（与托盘一致）；大尺寸母版见文件顶部的常量
  writeFileSync(path.join(PUBLIC, 'favicon.svg'), svgFavicon(), 'utf8')

  // PWA 大尺寸（母版直出）
  await shootSvg(page, svgMaster(), 192, path.join(PUBLIC, 'pwa-192x192.png'))
  await shootSvg(page, svgMaster(), 512, path.join(PUBLIC, 'pwa-512x512.png'))

  // maskable：两版都渲到构建目录便于对比，定稿版写入 public
  await shootMaskable(page, { bg: MASKABLE_BG_LIGHT, fill: 'url(#g)' }, 512, path.join(BUILD_DIR, 'maskable-light.png'))
  await shootMaskable(page, { bg: MASKABLE_BG_BRAND, fill: '#fff' }, 512, path.join(BUILD_DIR, 'maskable-brand.png'))
  const chosen = MASKABLE_CHOICE === 'brand' ? 'maskable-brand.png' : 'maskable-light.png'
  writeFileSync(path.join(PUBLIC, 'maskable-512x512.png'), readFileSync(path.join(BUILD_DIR, chosen)))

  // 托盘（32×32 透明 RGBA，小尺寸优化版按 2 倍渲染；系统缩到 16 时正好整数倍对半采样）
  copyFileSync(s32, path.join(TRAY_DIR, 'tray-icon.png'))

  // ICO 各尺寸 PNG（16/32 用小尺寸优化版，48/256 用母版）
  const icoItems = [
    { size: 16, buf: readFileSync(s16) },
    { size: 32, buf: readFileSync(s32) },
  ]
  for (const size of [48, 256]) {
    const out = path.join(BUILD_DIR, `ico-${size}.png`)
    await shootSvg(page, svgMaster(), size, out)
    icoItems.push({ size, buf: readFileSync(out) })
  }
  writeFileSync(path.join(TRAY_DIR, 'cirrus.ico'), buildIco(icoItems))
  await page.close()

  await verify()
}

// 产物清单：读 PNG / ICO 头确认尺寸与字节数
async function verify() {
  const pngSize = (p) => {
    const b = readFileSync(p)
    if (b.readUInt32BE(0) !== 0x89504e47) return '不是 PNG'
    return `${b.readUInt32BE(16)}×${b.readUInt32BE(20)}  ${b.length} 字节`
  }
  const files = [
    ['favicon.svg', path.join(PUBLIC, 'favicon.svg')],
    ['pwa-192x192.png', path.join(PUBLIC, 'pwa-192x192.png')],
    ['pwa-512x512.png', path.join(PUBLIC, 'pwa-512x512.png')],
    ['maskable-512x512.png', path.join(PUBLIC, 'maskable-512x512.png')],
    ['tray-icon.png', path.join(TRAY_DIR, 'tray-icon.png')],
    ['cirrus.ico', path.join(TRAY_DIR, 'cirrus.ico')],
  ]
  for (const [name, p] of files) {
    if (name.endsWith('.svg')) {
      console.log(`产出 ${name}  ${readFileSync(p, 'utf8').length} 字节`)
      continue
    }
    if (name.endsWith('.ico')) continue // ICO 单独在下面解析条目
    console.log(`产出 ${name}  ${pngSize(p)}`)
  }
  // ICO 条目
  const b = readFileSync(path.join(TRAY_DIR, 'cirrus.ico'))
  const n = b.readUInt16LE(4)
  const parts = []
  for (let i = 0; i < n; i++) {
    const o = 6 + i * 16
    parts.push(`${b[o] || 256}px/${b.readUInt32LE(o + 8)}B`)
  }
  console.log(`产出 cirrus.ico  ${b.length} 字节，ICONDIR+PNG 条目：${parts.join('  ')}`)
}

// ---------- 16px@1x 程序化验收（favicon / 托盘 / ICO 小条目所用几何）----------
// 把小尺寸优化版渲染成 16×16 位图（alpha ≥ 128 记为「有墨」），断言五条硬指标，全部打印实测数字。
// 任一条不满足 → ok=false，renderAll 据此跳过写盘并以非零退出码结束。
async function check16(page, pngPath) {
  const b64 = readFileSync(pngPath).toString('base64')
  const px = await page.evaluate(async (url) => {
    const img = new Image()
    img.src = url
    await img.decode()
    const c = document.createElement('canvas')
    c.width = 16
    c.height = 16
    const ctx = c.getContext('2d', { willReadFrequently: true })
    ctx.drawImage(img, 0, 0)
    return Array.from(ctx.getImageData(0, 0, 16, 16).data)
  }, 'data:image/png;base64,' + b64)
  const ink = (x, y) => px[(y * 16 + x) * 4 + 3] >= 128
  const count = (x0, x1, y0, y1) => {
    let n = 0
    for (let y = y0; y <= y1; y++) for (let x = x0; x <= x1; x++) if (ink(x, y)) n++
    return n
  }
  const lines = []
  const fails = []
  const judge = (no, ok, line) => {
    lines.push(`[16px 验收] ${no} ${line} ${ok ? '✓' : ' ✗ 不通过'}`)
    if (!ok) fails.push(no)
  }

  // ① 四个象限各 ≥ 8 个有墨像素（背脊 / 上臂 / 浪尾都得看得见，不「缺一块」）
  const qLT = count(1, 7, 1, 7)
  const qLB = count(1, 7, 8, 14)
  const qRT = count(8, 14, 1, 7)
  const qRB = count(8, 14, 8, 14)
  judge('①', qLT >= 8 && qLB >= 8 && qRT >= 8 && qRB >= 8,
    `象限墨数：左上=${qLT} 左下=${qLB} 右上=${qRT} 右下=${qRB}（各需 ≥8）`)

  // ② 开口通透：右侧中间区域 ≤ 4（C 的口子必须是开的）
  const open = count(10, 15, 6, 9)
  judge('②', open <= 4, `开口区(x10-15,y6-9)墨数=${open}（需 ≤4）`)

  // ③ 内腔通透：中心区域 ≤ 4
  const cavity = count(5, 8, 6, 9)
  judge('③', cavity <= 4, `内腔区(x5-8,y6-9)墨数=${cavity}（需 ≤4）`)

  // ④ 左缘竖向连续：x2-4 竖条里 y4..11 每行 ≥1（背脊不能断）
  const rowInk = []
  for (let y = 4; y <= 11; y++) rowInk.push(count(2, 4, y, y))
  judge('④', rowInk.every((n) => n >= 1), `左缘竖条(x2-4) y4..11 各行墨数=[${rowInk.join(',')}]（需全 ≥1）`)

  // ⑤ 主体占满：总墨 70–130，外接框 ≥13×13 且四边各留 ≥1 格
  let total = 0
  let bx0 = 16, bx1 = -1, by0 = 16, by1 = -1
  for (let y = 0; y < 16; y++)
    for (let x = 0; x < 16; x++)
      if (ink(x, y)) {
        total++
        if (x < bx0) bx0 = x
        if (x > bx1) bx1 = x
        if (y < by0) by0 = y
        if (y > by1) by1 = y
      }
  const bw = bx1 - bx0 + 1
  const bh = by1 - by0 + 1
  const edgeInk = bx0 === 0 || by0 === 0 || bx1 === 15 || by1 === 15
  judge('⑤', total >= 70 && total <= 130 && bw >= 13 && bh >= 13 && !edgeInk,
    `总墨=${total}（需 70-130）；外接框 ${bw}×${bh} @(${bx0},${by0})-(${bx1},${by1})（需 ≥13×13）；四边留白=${bx0}/${15 - bx1}/${by0}/${15 - by1} 格（需各 ≥1）`)

  return { ok: fails.length === 0, lines, fails }
}

// ---------- 16px 小尺寸对照图（--check）----------
// 一行排开（最近邻放大 8 倍）：favicon 几何 16px@1x | 20px | 24px | 32px | 母版 128px 对照；
// 白底 / 深底各一行，供逐格目检。输出 logo/check-16.png。
async function composeCheck16(browser) {
  const b64 = (p) => readFileSync(p).toString('base64')
  const cell = (src, px, zoom, bg) =>
    `<div class="cell" style="background:${bg}"><img src="data:image/png;base64,${src}" ` +
    `style="width:${px * zoom}px;height:${px * zoom}px;image-rendering:pixelated"></div>`
  const col = (label, html) => `<div class="col"><div class="lbl">${label}</div>${html}</div>`

  const master128 = b64(path.join(BUILD_DIR, 'ico-256.png')) // 母版 256 已渲，等比缩显示为 128
  const items = [
    ['16px@1x', 's16-16.png', 16, 8],
    ['20px', 's16-20.png', 20, 8],
    ['24px', 's16-24.png', 24, 8],
    ['32px', 's16-32.png', 32, 8],
    ['母版 128（对照）', 'ico-256.png', 128, 1],
  ]
  const row = (bg) =>
    `<div class="row">${items.map(([label, f, px, zoom]) => col(label, cell(b64(path.join(BUILD_DIR, f)), px, zoom, bg))).join('')}</div>`
  const html = `<!doctype html><meta charset="utf-8"><style>
    body{margin:0;padding:16px;background:#fff;font:13px/1.4 sans-serif;color:#222}
    .row{display:flex;align-items:flex-end;gap:14px;margin-bottom:10px}
    .col{display:flex;flex-direction:column;align-items:center;gap:4px}
    .cell{display:flex;align-items:center;justify-content:center}
    .lbl{font-weight:600}
  </style>
  ${row('#ffffff')}
  ${row('#202020')}
  `
  const page = await browser.newPage()
  await page.setViewport({ width: 1180, height: 720, deviceScaleFactor: 1 })
  await page.setContent(html)
  await new Promise((r) => setTimeout(r, 300))
  mkdirSync(CHECK16_DIR, { recursive: true })
  const out = path.join(CHECK16_DIR, 'check-16.png')
  await page.screenshot({ path: out })
  await page.close()
  console.log(`16px 对照图 → ${out}`)
}

// ---------- 对照图（--check=N）----------
// 一行排开：原图 128 | 矢量母版 128 | 48 | 32 | 16；
// 32 / 16（含托盘版）各放白底、深底 #202020、中灰底 #767678 三种衬底并最近邻放大 4 倍；
// 另附 maskable 两版的圆形遮罩预览。
async function composeCheck(browser, round) {
  if (!existsSync(REF_PNG)) {
    console.log(`参考图不存在（${REF_PNG}），跳过全尺寸对照图 check-${round}.png`)
    return
  }
  const b64 = (p) => readFileSync(p).toString('base64')
  const cell = (src, px, zoom = 1, bg = 'transparent') =>
    `<div class="cell" style="background:${bg}"><img src="data:image/png;base64,${src}" ` +
    `style="width:${px * zoom}px;height:${px * zoom}px;image-rendering:${zoom > 1 ? 'pixelated' : 'auto'}"></div>`
  const group = (label, html) => `<div class="grp"><div class="lbl">${label}</div><div class="row">${html}</div></div>`

  // 母版 128 单独渲一版（对照图用）
  const page0 = await browser.newPage()
  await shootSvg(page0, svgMaster(), 128, path.join(BUILD_DIR, 'check-master-128.png'))
  await page0.close()
  const master128 = b64(path.join(BUILD_DIR, 'check-master-128.png'))
  // 母版各尺寸（48 / 32 / 16 已由 renderAll 渲到构建目录）
  const m48 = b64(path.join(BUILD_DIR, 'ico-48.png'))
  const m32 = b64(path.join(BUILD_DIR, 's16-32.png'))
  const m16 = b64(path.join(BUILD_DIR, 's16-16.png'))
  const tray32 = b64(path.join(TRAY_DIR, 'tray-icon.png'))
  const tray16 = b64(path.join(BUILD_DIR, 'ico-16.png')) // 16 的 ICO 条目即托盘版
  const orig = b64(REF_PNG)
  const maskL = b64(path.join(BUILD_DIR, 'maskable-light.png'))
  const maskB = b64(path.join(BUILD_DIR, 'maskable-brand.png'))

  const BGS = [
    ['白', '#ffffff'],
    ['深', '#202020'],
    ['灰', '#767678'],
  ]
  const html = `<!doctype html><meta charset="utf-8"><style>
    body{margin:0;padding:16px;background:#fff;font:13px/1.4 sans-serif;color:#222}
    .row{display:flex;align-items:flex-start;gap:10px}
    .cell{display:flex;align-items:center;justify-content:center}
    .grp{margin-bottom:14px}.lbl{font-weight:600;margin-bottom:4px}
    .circ{border-radius:50%;overflow:hidden;width:256px;height:256px}
  </style>
  ${group('对照：原图 a-2 @128 | 矢量母版 @128', cell(orig, 128) + cell(master128, 128))}
  ${group('原图 32（放大4倍，三衬底）', BGS.map(([, c]) => cell(orig, REF_NATIVE, (4 * 32) / REF_NATIVE, c)).join(''))}
  ${group('原图 16（放大4倍，三衬底）', BGS.map(([, c]) => cell(orig, REF_NATIVE, (4 * 16) / REF_NATIVE, c)).join(''))}
  ${group('母版 48（三衬底）', BGS.map(([, c]) => cell(m48, 48, 1, c)).join(''))}
  ${group('小尺寸版 32（放大4倍，三衬底）', BGS.map(([, c]) => cell(m32, 32, 4, c)).join(''))}
  ${group('小尺寸版 16（放大4倍，三衬底）', BGS.map(([, c]) => cell(m16, 16, 4, c)).join(''))}
  ${group('托盘版 32（放大4倍，三衬底）', BGS.map(([, c]) => cell(tray32, 32, 4, c)).join(''))}
  ${group('托盘版 16（放大4倍，三衬底）', BGS.map(([, c]) => cell(tray16, 16, 4, c)).join(''))}
  ${group('maskable 圆形遮罩预览：左=浅紫白底+渐变C，右=品牌紫底+白C',
    `<div class="row"><div class="circ"><img src="data:image/png;base64,${maskL}" width="256" height="256"></div>` +
    `<div class="circ"><img src="data:image/png;base64,${maskB}" width="256" height="256"></div></div>`)}
  `
  const page = await browser.newPage()
  await page.setViewport({ width: 1500, height: 900, deviceScaleFactor: 1 })
  await page.setContent(html)
  await new Promise((r) => setTimeout(r, 300))
  const out = path.join(CHECK_DIR, `check-${round}.png`)
  await page.screenshot({ path: out, fullPage: true })
  await page.close()
  console.log(`对照图 → ${out}`)
  await composeDiff(browser, round, b64(path.join(PUBLIC, 'pwa-512x512.png')))
}

// 神似度 diff 图：原图与矢量母版各自按「墨迹外接框」对齐到同一目标框（460×385），
// 并排之外再给一张 50% 叠加，错位 / 形变一眼可见。
// 墨迹框数据来自 --analyze（参考图 2048 系）与母版设计坐标（64 系）。
async function composeDiff(browser, round, master512B64) {
  const BOX = { x: 26, y: 63.5, w: 460, h: 385 } // 目标框（512 容器内）
  const REF_FRAC = { x0: 392 / 2048, y0: 380 / 2048, w: (1881 - 392) / 2048, h: (1626 - 380) / 2048 }
  const MY_FRAC = { x0: 5.1 / 64, y0: 9.5 / 64, w: (58.8 - 5.1) / 64, h: (54.5 - 9.5) / 64 }
  const place = (frac, imgSize = 512) => {
    const s = BOX.w / (frac.w * imgSize)
    const size = imgSize * s
    return {
      width: size,
      left: BOX.x - frac.x0 * size,
      top: BOX.y - frac.y0 * size,
    }
  }
  const o = place(REF_FRAC)
  const m = place(MY_FRAC)
  const img = (b64, css) => `<img src="data:image/png;base64,${b64}" style="position:absolute;${css}">`
  const cssOf = (p) => `left:${p.left}px;top:${p.top}px;width:${p.width}px;height:${p.width}px`
  const panel = (inner, label) =>
    `<div class="pnl"><div style="position:relative;width:512px;height:512px;background:#fff;overflow:hidden">${inner}</div><div class="lbl">${label}</div></div>`
  const html = `<!doctype html><meta charset="utf-8"><style>
    body{margin:0;padding:16px;background:#fff;font:13px/1.4 sans-serif;color:#222;display:flex;gap:16px}
    .pnl .lbl{font-weight:600;margin-top:4px}
  </style>
  ${panel(img(origB64(), cssOf(o)), '原图（墨迹框对齐）')}
  ${panel(img(master512B64, cssOf(m)), '矢量母版（墨迹框对齐）')}
  ${panel(img(origB64(), cssOf(o)) + img(master512B64, cssOf(m)) + `<div style="position:absolute;left:${BOX.x}px;top:${BOX.y}px;width:${BOX.w}px;height:${BOX.h}px;border:1px dashed #d4d4d8"></div>`, '50% 叠加（虚线框为目标框）')}
  `
  const page = await browser.newPage()
  await page.setViewport({ width: 1650, height: 620, deviceScaleFactor: 1 })
  await page.setContent(html)
  await new Promise((r) => setTimeout(r, 200))
  const out = path.join(CHECK_DIR, `diff-${round}.png`)
  await page.screenshot({ path: out })
  await page.close()
  console.log(`diff 图 → ${out}`)
}

// 参考图 base64（diff 图用，惰性读取）
let origCache = null
function origB64() {
  if (!origCache) origCache = readFileSync(REF_PNG).toString('base64')
  return origCache
}

// ---------- 参考图测量（--analyze）----------
// 在 canvas 上读像素：外接框、若干条扫描线上的实心游程、网格取色。
// 输出同时给参考图像素坐标与换算到 64 单位画布的 (u,v)（按主体占 84% 居中）。
async function analyze(browser) {
  const page = await browser.newPage()
  const dataUrl = 'data:image/png;base64,' + readFileSync(REF_PNG).toString('base64')
  const res = await page.evaluate(async (dataUrl) => {
    const img = new Image()
    img.src = dataUrl
    await img.decode()
    const c = document.createElement('canvas')
    c.width = img.naturalWidth
    c.height = img.naturalHeight
    const ctx = c.getContext('2d', { willReadFrequently: true })
    ctx.drawImage(img, 0, 0)
    const { data, width: W, height: H } = ctx.getImageData(0, 0, c.width, c.height)
    // 实心（非白底）判定：饱和度足够或亮度偏低；淡水印（高亮低饱和）不算
    const ink = (i) => {
      const r = data[i], g = data[i + 1], b = data[i + 2]
      const mx = Math.max(r, g, b), mn = Math.min(r, g, b)
      return mx - mn > 40 || (r + g + b) / 3 < 180
    }
    let x0 = W, x1 = 0, y0 = H, y1 = 0
    for (let y = 0; y < H; y++)
      for (let x = 0; x < W; x++)
        if (ink((y * W + x) * 4)) {
          if (x < x0) x0 = x
          if (x > x1) x1 = x
          if (y < y0) y0 = y
          if (y > y1) y1 = y
        }
    const NL = 36
    const runs = []
    for (let k = 0; k < NL; k++) {
      const y = Math.round(y0 + ((y1 - y0) * k) / (NL - 1))
      const row = []
      let s = -1
      for (let x = x0; x <= x1 + 1; x++) {
        const on = x <= x1 && ink((y * W + x) * 4)
        if (on && s < 0) s = x
        if (!on && s >= 0) {
          row.push([s, x - 1])
          s = -1
        }
      }
      runs.push({ y, row })
    }
    const vruns = []
    for (let k = 0; k < NL; k++) {
      const x = Math.round(x0 + ((x1 - x0) * k) / (NL - 1))
      const col = []
      let s = -1
      for (let y = y0; y <= y1 + 1; y++) {
        const on = y <= y1 && ink((y * W + x) * 4)
        if (on && s < 0) s = y
        if (!on && s >= 0) {
          col.push([s, y - 1])
          s = -1
        }
      }
      vruns.push({ x, col })
    }
    // 网格取色：每格内实心像素的平均色（看渐变场）
    const cells = []
    const G = 5
    for (let gy = 0; gy < G; gy++)
      for (let gx = 0; gx < G; gx++) {
        let r = 0, g = 0, b = 0, n = 0
        const cx0 = Math.floor(x0 + ((x1 - x0) * gx) / G), cx1 = Math.ceil(x0 + ((x1 - x0) * (gx + 1)) / G)
        const cy0 = Math.floor(y0 + ((y1 - y0) * gy) / G), cy1 = Math.ceil(y0 + ((y1 - y0) * (gy + 1)) / G)
        for (let y = cy0; y < cy1; y++)
          for (let x = cx0; x < cx1; x++)
            if (ink((y * W + x) * 4)) {
              r += data[(y * W + x) * 4]
              g += data[(y * W + x) * 4 + 1]
              b += data[(y * W + x) * 4 + 2]
              n++
            }
        cells.push([gx, gy, n ? `rgb(${Math.round(r / n)},${Math.round(g / n)},${Math.round(b / n)})` : '—'])
      }
    return { W, H, bbox: [x0, y0, x1, y1], runs, vruns, cells }
  }, dataUrl)
  await page.close()

  const [bx0, by0, bx1, by1] = res.bbox
  const w = bx1 - bx0 + 1, h = by1 - by0 + 1
  const s = 53.76 / Math.max(w, h) // 主体 84% of 64
  const u = (x) => (32 - (w * s) / 2 + (x - bx0) * s).toFixed(1)
  const v = (y) => (32 - (h * s) / 2 + (y - by0) * s).toFixed(1)
  console.log(`参考图 ${res.W}×${res.H}；主体外接框 x[${bx0},${bx1}] y[${by0},${by1}]（${w}×${h}）`)
  console.log(`换算：u=(${u(bx0)}→${u(bx1)}) v=(${v(by0)}→${v(by1)}) scale=${s.toFixed(5)}`)
  console.log('---- 横向扫描线（y: [x起,x终] … | (u,v)）----')
  for (const { y, row } of res.runs)
    console.log(`y=${y} v=${v(y)}: ${row.map(([a, b]) => `[${a},${b}]u:${u(a)}→${u(b)}`).join(' ')}`)
  console.log('---- 纵向扫描线（x: [y起,y终] …）----')
  for (const { x, col } of res.vruns)
    console.log(`x=${x} u=${u(x)}: ${col.map(([a, b]) => `[${a},${b}]v:${v(a)}→${v(b)}`).join(' ')}`)
  console.log('---- 5×5 网格取色 ----')
  for (const [gx, gy, rgb] of res.cells) console.log(`格(${gx},${gy}): ${rgb}`)
}

main()
