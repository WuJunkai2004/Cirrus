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

const browser = await puppeteer.launch({ executablePath, headless: true, args: ['--no-sandbox'] })
const page = await browser.newPage()
await page.setViewport({ width: 1440, height: 900 })

// 统计 /api/thumb 网络请求（fromNetwork 标记是否真发了请求）
let thumbNet = 0
page.on('request', (req) => {
  if (req.url().includes('/api/thumb')) thumbNet += 1
})

await page.goto('http://127.0.0.1:13900/', { waitUntil: 'networkidle2', timeout: 30000 })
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

await page.evaluate(() => {
  const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
  pinia._s.get('ui').go('files')
  const tabs = pinia._s.get('tabs')
  const tab = tabs.addTab('/手机图片')
  tabs.activateTab(tab.id)
})
await new Promise((r) => setTimeout(r, 5000)) // 首次：磁盘缓存落盘

const first = await page.evaluate(() => {
  const imgs = [...document.querySelectorAll('.file-item img')]
  return {
    imgs: imgs.length,
    loaded: imgs.filter((i) => i.complete && i.naturalWidth > 0).length,
    stableUrl: imgs[0]?.src.startsWith('http://127.0.0.1:13900/api/thumb'),
  }
})
console.log('首次进入:', JSON.stringify(first), '| 网络请求:', thumbNet)

// 离开再回来：应零网络请求（浏览器 7 天强缓存）
await goto('/')
await new Promise((r) => setTimeout(r, 1200))
const before = thumbNet
await goto('/手机图片')
await new Promise((r) => setTimeout(r, 2500))

const second = await page.evaluate(() => {
  const imgs = [...document.querySelectorAll('.file-item img')]
  return {
    imgs: imgs.length,
    loaded: imgs.filter((i) => i.complete && i.naturalWidth > 0).length,
  }
})
console.log('二次进入:', JSON.stringify(second), '| 新增网络请求:', thumbNet - before, thumbNet - before === 0 ? '(浏览器缓存命中 PASS)' : '')

await page.screenshot({ path: 'verify-thumbs2.png' })
await browser.close()
