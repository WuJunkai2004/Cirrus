// 诊断2：谁在设置 backdrop-filter: blur(40px)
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
await new Promise((r) => setTimeout(r, 1200))

const report = await page.evaluate(() => {
  const out = { elements: [], rules: [] }
  document.querySelectorAll('.cirrus-glass').forEach((el, i) => {
    const cs = getComputedStyle(el)
    out.elements.push({
      i,
      tag: el.tagName,
      cls: el.className.slice(0, 80),
      backdrop: cs.backdropFilter,
    })
  })
  for (const sheet of document.styleSheets) {
    let rules
    try {
      rules = sheet.cssRules
    } catch {
      continue
    }
    const walk = (list) => {
      for (const rule of list) {
        if (rule.cssRules) walk(rule.cssRules)
        if (rule.style && rule.style.backdropFilter) {
          out.rules.push({
            selector: rule.selectorText ?? rule.name ?? '?',
            value: rule.style.backdropFilter,
          })
        }
      }
    }
    walk(rules)
  }
  return out
})

console.log('=== .glass 元素 ===')
for (const e of report.elements) console.log(JSON.stringify(e))
console.log('=== 含 backdrop-filter 的规则 ===')
for (const r of report.rules) console.log(JSON.stringify(r))

// 顺便验证滑杆（正确的 pinia 访问方式）
const probe = () =>
  page.evaluate(() => {
    const el = document.querySelector('.cirrus-glass')
    return {
      varOnHtml: document.documentElement.style.getPropertyValue('--app-blur'),
      backdrop: el ? getComputedStyle(el).backdropFilter : null,
    }
  })

const setBlur = async (v) => {
  await page.evaluate((val) => {
    const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
    const store = pinia._s.get('settings')
    store.setBlur(val)
  }, v)
  await new Promise((r) => setTimeout(r, 300))
  console.log(`blur=${v}px 后:`, JSON.stringify(await probe()))
}

await setBlur(0)
await setBlur(39)

await browser.close()
