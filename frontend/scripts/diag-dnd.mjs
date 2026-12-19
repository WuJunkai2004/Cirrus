// 端到端验证：框选（marquee）+ 内部拖拽移动（需后端 13900 运行）
import puppeteer from 'puppeteer-core'
import { existsSync } from 'node:fs'

const CHROME_PATHS = [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
]
const executablePath = process.env.CHROME_PATH ?? CHROME_PATHS.find((p) => existsSync(p))

const browser = await puppeteer.launch({ executablePath, headless: true, args: ['--no-sandbox'] })
const page = await browser.newPage()
await page.setViewport({ width: 1440, height: 900 })
await page.goto('http://127.0.0.1:13900/', { waitUntil: 'networkidle2', timeout: 30000 })
await new Promise((r) => setTimeout(r, 1000))

// 进入 /手机图片
await page.evaluate(async () => {
  const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
  await new Promise((r) => setTimeout(r, 300))
  const tabs = pinia._s.get('tabs')
  const tab = tabs.addTab('files', '/手机图片')
  tabs.activateTab(tab.id)
})
await new Promise((r) => setTimeout(r, 3500))

// 目录数据（区分文件/文件夹）
const listing = await page.evaluate(async () => {
  const r = await fetch('/api/files/list?path=' + encodeURIComponent('/手机图片') + '&page_size=500')
  return r.json()
})
const fileNames = listing.items.filter((i) => i.kind === 'file').map((i) => i.name)
const dirNames = listing.items.filter((i) => i.kind === 'dir').map((i) => i.name)

// 归还此前误移的文件
for (const stray of ['d632c5f7feb61ed5dca6d5bba3625ecd.jpeg']) {
  if (!fileNames.includes(stray)) {
    await page.evaluate(async (s) => {
      await fetch('/api/files/move', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ sources: ['/手机图片/2024端午出游/' + s], target_dir: '/手机图片' }),
      })
    }, stray)
    fileNames.push(stray)
    console.log('已归还:', stray)
  }
}
console.log('目录下: 文件', fileNames.length, '个 | 文件夹', dirNames.length, '个 ->', dirNames.join(', '))

// 观察网络与控制台错误
page.on('response', (res) => {
  if (res.url().includes('/api/files/move')) {
    console.log('[move 响应]', res.status(), res.url())
  }
})
page.on('console', (msg) => {
  if (msg.type() === 'error') console.log('[console.error]', msg.text())
})

// ---------- 1) 框选：挑实际渲染位置相邻的两个文件项，从下方空白起拖 ----------
const { pair, maxY, kindMap } = await page.evaluate(
  (names) => {
    const kinds = {}
    for (const n of names) kinds[n[0]] = n[1]
    const out = []
    document.querySelectorAll('[data-file-item]').forEach((el) => {
      const r = el.getBoundingClientRect()
      out.push({ name: el.dataset.fileItem, x: r.x, y: r.y, w: r.width, h: r.height })
    })
    out.sort((a, b) => a.y - b.y || a.x - b.x)
    // 从列表末尾（最后一行）往前找相邻文件对：矩形扫描范围最小
    let pr = null
    for (let i = out.length - 2; i >= 0; i--) {
      const a = out[i]
      const b = out[i + 1]
      if (kinds[a.name] !== 'file' || kinds[b.name] !== 'file') continue
      if (Math.abs(a.y - b.y) < 4 && b.x > a.x && b.x - (a.x + a.w) < 12) {
        pr = [a, b]
        break
      }
    }
    const bottom = out.reduce((m, o) => Math.max(m, o.y + o.h), 0)
    return { pair: pr, maxY: bottom, kindMap: kinds }
  },
  fileNames.map((n) => [n, listing.items.find((i) => i.name === n)?.kind])
)

if (!pair) throw new Error('找不到相邻文件对')
const [p1, p2] = pair
// 起点在最后一行下方的空白（y 已出所有条目，x 贴着 p1 左缘，矩形不侵入左邻项）
const startX = p1.x - 2
const startY = maxY + 15
const endX = p2.x + p2.w + 15
const endY = p1.y + p1.h / 2

await page.mouse.move(startX, startY)
await page.mouse.down()
for (let i = 1; i <= 8; i++) {
  await page.mouse.move(startX + ((endX - startX) * i) / 8, startY + ((endY - startY) * i) / 8)
}
await page.mouse.up()
await new Promise((r) => setTimeout(r, 300))

const selAfterMarquee = await page.evaluate(() => {
  const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
  const tabs = pinia._s.get('tabs')
  const t = tabs.activeTab
  const leaves = []
  const walk = (node) => {
    if (node.type === 'leaf') leaves.push(node.view)
    else node.children.forEach(walk)
  }
  walk(t.pane)
  const s = leaves[0].selection
  // 响应式 Proxy 经 CDP 序列化会变成 {0:..} 对象，先在页内转纯 JSON
  return JSON.parse(JSON.stringify(s ?? []))
})
console.log(
  '框选结果:',
  JSON.stringify(selAfterMarquee),
  '预期:',
  [p1.name, p2.name].join(' + '),
  '->',
  selAfterMarquee.length === 2 && selAfterMarquee.includes(p1.name) && selAfterMarquee.includes(p2.name)
    ? 'PASS'
    : 'FAIL'
)

await page.screenshot({ path: 'verify-marquee.png' })

// ---------- 2) 内部拖拽：把选中的两个文件拖入第一个文件夹 ----------
const targetDir = '/手机图片/' + dirNames[0]
await page.evaluate(
  ({ n1, n2, dirName }) => {
    const mk = (type) => new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: new DataTransfer() })
    const src = document.querySelector(`[data-file-item="${CSS.escape(n1)}"]`)
    const dst = document.querySelector(`[data-file-item="${CSS.escape(dirName)}"]`)
    src.dispatchEvent(mk('dragstart'))
    dst.dispatchEvent(mk('dragover'))
    dst.dispatchEvent(mk('drop'))
    src.dispatchEvent(mk('dragend'))
  },
  { n1: p1.name, n2: p2.name, dirName: dirNames[0] }
)
await new Promise((r) => setTimeout(r, 3000))

const check = await page.evaluate(async (dir) => {
  const r = await fetch('/api/files/list?path=' + encodeURIComponent(dir) + '&page_size=500')
  return r.json()
}, targetDir)
const movedBoth = check.items.filter((i) => i.name === p1.name || i.name === p2.name).length
console.log(`拖入 ${dirNames[0]} 后: 命中 ${movedBoth}/2 ->`, movedBoth === 2 ? 'PASS' : 'FAIL')

// ---------- 清理：把拖入的两个文件移回根目录 ----------
await page.evaluate(
  async ({ dir, names }) => {
    await fetch('/api/files/move', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        sources: names.map((n) => dir + '/' + n).filter((p) => p.includes('/手机图片/' + dir.split('/').pop())),
        target_dir: '/手机图片',
      }),
    })
  },
  { dir: targetDir, names: [p1.name, p2.name] }
)
await new Promise((r) => setTimeout(r, 1500))
const root2 = await page.evaluate(async () => {
  const r = await fetch('/api/files/list?path=' + encodeURIComponent('/手机图片') + '&page_size=500')
  return r.json()
})
console.log('清理后根目录文件数:', root2.items.filter((i) => i.kind === 'file').length)

await browser.close()
