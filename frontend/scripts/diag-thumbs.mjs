// 端到端验证：缩略图稳定 URL + 两级缓存（需后端 13900 运行）
import puppeteer from 'puppeteer-core'
import { existsSync } from 'node:fs'

const CHROME_PATHS = [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
]
const executablePath = process.env.CHROME_PATH ?? CHROME_PATHS.find((p) => existsSync(p))
const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const ROOT = process.env.CIRRUS_DIR ?? '/手机图片'

const browser = await puppeteer.launch({ executablePath, headless: true, args: ['--no-sandbox'] })
const page = await browser.newPage()
await page.setViewport({ width: 1440, height: 900 })

// 统计 /api/thumb 网络请求（fromNetwork 标记是否真发了请求）
let thumbNet = 0
page.on('request', (req) => {
  if (req.url().includes('/api/thumb')) thumbNet += 1
})

/** 样本目录：ROOT 下有直属图片就用它，否则找第一个有直属图片的子目录（账号内容会变，别写死） */
async function pickSampleDir() {
  const list = async (dir) => {
    const r = await fetch(`${API}/api/files/list?path=${encodeURIComponent(dir)}&page_size=200`)
    return (await r.json()).items ?? []
  }
  const hasImages = (items) => items.some((i) => i.kind === 'file' && /\.(jpe?g|png|gif|webp|bmp|avif)$/i.test(i.name))
  const top = await list(ROOT)
  if (hasImages(top)) return ROOT
  for (const d of top.filter((i) => i.kind === 'dir')) {
    const dir = `${ROOT.replace(/\/+$/, '')}/${d.name}`
    if (hasImages(await list(dir))) return dir
  }
  return ROOT
}
const DIR = await pickSampleDir()
console.log(`样本目录：${DIR}`)

await page.goto(API + '/', { waitUntil: 'networkidle2', timeout: 30000 })
await new Promise((r) => setTimeout(r, 800))

async function goto(dir) {
  await page.evaluate(async (d) => {
    const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
    const tabs = pinia._s.get('tabs')
    const tab = tabs.activeTab
    const leaves = []
    const walk = (node) => {
      if (node.type === 'leaf') leaves.push(node.view)
      else node.children.forEach(walk)
    }
    walk(tab.pane)
    tabs.navigate(leaves[0].id, d)
  }, dir)
}

await page.evaluate((dir) => {
  const tabs = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia._s.get('tabs')
  tabs.activateTab(tabs.addTab('files', dir).id)
}, DIR)
await new Promise((r) => setTimeout(r, 5000)) // 首次：磁盘缓存落盘

const first = await page.evaluate(() => {
  const imgs = [...document.querySelectorAll('.file-item img')]
  return {
    imgs: imgs.length,
    loaded: imgs.filter((i) => i.complete && i.naturalWidth > 0).length,
    stableUrl: imgs[0]?.src.startsWith('/api/thumb') || imgs[0]?.src.includes('/api/thumb'),
  }
})
console.log('首次进入:', JSON.stringify(first), '| 网络请求:', thumbNet)

// 离开再回来：应零网络请求（浏览器 7 天强缓存）
await goto('/')
await new Promise((r) => setTimeout(r, 1200))
const before = thumbNet
await goto(DIR)
await new Promise((r) => setTimeout(r, 2500))

const second = await page.evaluate(() => {
  const imgs = [...document.querySelectorAll('.file-item img')]
  return {
    imgs: imgs.length,
    loaded: imgs.filter((i) => i.complete && i.naturalWidth > 0).length,
  }
})
console.log(
  '二次进入:',
  JSON.stringify(second),
  '| 新增网络请求:',
  thumbNet - before,
  thumbNet - before === 0 ? '(浏览器缓存命中 PASS)' : ''
)

await page.screenshot({ path: 'verify-thumbs2.png' })
await browser.close()
