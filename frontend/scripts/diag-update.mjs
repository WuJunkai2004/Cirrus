// 一次性端到端：前端自更新（真服务上的 Service Worker 更新 → 安全时机重载）。
// 每个场景各开一个独立的隐身上下文（各自的 SW 注册）；「新版本」= 给 frontend/dist/sw.js
// 追加一行注释（脚本开始时备份、结束时逐字节恢复，不用重新构建）。
// 全程只读：不发任何写请求；弹窗只开不提交。
// 前置：调试服务运行在 13900（release 或 debug 均可，debug 直接读磁盘上的 dist）。
// 验证的是安全时机的判定：空闲时自动重载且只一次；弹窗开着 / 刚按过键 / 焦点在输入框 /
// 请求在途 / 后台且有请求在途时不重载，条件解除后才重载。
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import puppeteer from 'puppeteer-core'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const SW = fileURLToPath(new URL('../dist/sw.js', import.meta.url))
const CHROME_PATHS = [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
]
const executablePath = process.env.CHROME_PATH ?? CHROME_PATHS.find((p) => existsSync(p))
if (!executablePath) {
  console.error('未找到 Chrome/Edge，请设置 CHROME_PATH 环境变量')
  process.exit(2)
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const results = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${!ok && detail ? '  — ' + detail : ''}`)
}

let probe = 0
/** 让下一版 SW 与当前已安装的不同（只追加注释，不影响行为） */
function bumpSw() {
  probe += 1
  writeFileSync(SW, `${readFileSync(SW, 'utf8')}\n// diag-update probe ${probe} ${Date.now()}\n`)
}

/** 新上下文里加载页面并等 SW 接管；loads 统计文档加载次数（基线 1） */
async function openControlled(browser) {
  const ctx = await browser.createBrowserContext()
  const page = await ctx.newPage()
  let loads = 0
  page.on('load', () => {
    loads += 1
  })
  page.on('pageerror', (e) => check('页面没有未捕获的异常', false, String(e).slice(0, 160)))
  await page.goto(API + '/', { waitUntil: 'load', timeout: 60000 })
  await page.waitForFunction(
    async () => {
      const reg = await navigator.serviceWorker.getRegistration()
      return !!reg && !!navigator.serviceWorker.controller && reg.active?.state === 'activated'
    },
    { timeout: 30000 },
  )
  await sleep(1500)
  return { ctx, page, loads: () => loads }
}

async function triggerUpdate(page) {
  await page.evaluate(async () => {
    const reg = await navigator.serviceWorker.getRegistration()
    await reg.update()
  })
}

async function waitLoads(loads, want, timeout) {
  const end = Date.now() + timeout
  while (Date.now() < end) {
    if (loads() >= want) return true
    await sleep(100)
  }
  return false
}

/** 进设置页并扣住 /api/system/info，让页面里始终有一个在途请求；返回放行函数 */
async function holdInFlight(page) {
  await page.setRequestInterception(true)
  const held = []
  let hold = true
  page.on('request', (req) => {
    if (hold && new URL(req.url()).pathname === '/api/system/info') held.push(req)
    else req.continue().catch(() => {})
  })
  await page.evaluate(() => {
    const b = [...document.querySelectorAll('aside button')].find((x) => x.textContent.trim() === '设置')
    b.click()
  })
  const end = Date.now() + 8000
  while (Date.now() < end && held.length === 0) await sleep(100)
  return {
    count: () => held.length,
    release: () => {
      hold = false
      for (const r of held) r.continue().catch(() => {})
    },
  }
}

/** 打开一个不会提交的占位弹窗（走 dialogs store，与界面上的入口同一渲染路径） */
async function openPlaceholderDialog(page) {
  await page.evaluate(() => {
    const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
    pinia._s.get('dialogs').open({
      kind: 'prompt',
      title: 'diag-update',
      label: '占位，不会提交',
      value: '',
      submit: () => {},
    })
  })
  await page.waitForFunction(() => document.body.innerText.includes('diag-update'))
}

if (!existsSync(SW)) {
  console.error(`找不到 ${SW}：先 npm run build`)
  process.exit(2)
}
const swBackup = readFileSync(SW)
const browser = await puppeteer.launch({ executablePath, headless: true, args: ['--no-sandbox'] })

try {
  // S1：空闲状态下发现新版本 → 自动重载一次，且只一次
  {
    const { ctx, page, loads } = await openControlled(browser)
    check('S1 首次安装 SW 不会触发重载', loads() === 1, `loads=${loads()}`)
    await sleep(3500)
    bumpSw()
    await triggerUpdate(page)
    check('S1 空闲：发现新版本后自动重载', await waitLoads(loads, 2, 15000), `loads=${loads()}`)
    await sleep(6000)
    check('S1 只重载一次', loads() === 2, `loads=${loads()}`)
    await ctx.close()
  }

  // S2：弹窗开着不重载；关掉弹窗（按键）后 3 秒内仍不重载，之后重载
  {
    const { ctx, page, loads } = await openControlled(browser)
    await openPlaceholderDialog(page)
    await sleep(3500)
    bumpSw()
    await triggerUpdate(page)
    await sleep(8000)
    check('S2 弹窗开着：不重载', loads() === 1, `loads=${loads()}`)
    await page.keyboard.press('Escape')
    await page.waitForFunction(() => !document.body.innerText.includes('diag-update'))
    await sleep(2500)
    check('S2 关掉弹窗后 3 秒内不重载（刚操作过）', loads() === 1, `loads=${loads()}`)
    check('S2 之后自动重载一次', await waitLoads(loads, 2, 12000), `loads=${loads()}`)
    await ctx.close()
  }

  // S3：刚按过键 → 至少 3 秒不重载，之后重载
  {
    const { ctx, page, loads } = await openControlled(browser)
    await sleep(3500)
    bumpSw()
    await triggerUpdate(page)
    await page.keyboard.press('Shift')
    const t = Date.now()
    await sleep(2500)
    check('S3 按键后 2.5 秒内不重载', loads() === 1, `loads=${loads()}`)
    const ok = await waitLoads(loads, 2, 15000)
    const dt = ((Date.now() - t) / 1000).toFixed(1)
    check('S3 之后自动重载一次（按键后 ≥ 3 秒）', ok && Number(dt) >= 2.9, `loads=${loads()} 距按键 ${dt}s`)
    await ctx.close()
  }

  // S4：焦点在输入框里不重载；失焦后重载
  {
    const { ctx, page, loads } = await openControlled(browser)
    await page.evaluate(() => {
      const i = document.createElement('input')
      i.id = 'diag-update-input'
      document.body.appendChild(i)
      i.focus()
    })
    await sleep(3500)
    bumpSw()
    await triggerUpdate(page)
    await sleep(8000)
    check('S4 焦点在输入框：不重载', loads() === 1, `loads=${loads()}`)
    await page.evaluate(() => document.getElementById('diag-update-input').blur())
    check('S4 失焦后自动重载一次', await waitLoads(loads, 2, 10000), `loads=${loads()}`)
    await ctx.close()
  }

  // S5：有请求在途不重载；放行后重载
  {
    const { ctx, page, loads } = await openControlled(browser)
    const hold = await holdInFlight(page)
    check('S5 已扣住一个在途请求', hold.count() >= 1, `count=${hold.count()}`)
    await sleep(4500)
    bumpSw()
    await triggerUpdate(page)
    await sleep(8000)
    check('S5 请求在途：不重载', loads() === 1, `loads=${loads()}`)
    hold.release()
    check('S5 放行后自动重载一次', await waitLoads(loads, 2, 10000), `loads=${loads()}`)
    await ctx.close()
  }

  // S6：页面在后台且有请求在途 → 不重载；放行后直接重载
  {
    const { ctx, page, loads } = await openControlled(browser)
    const hold = await holdInFlight(page)
    const front = await ctx.newPage()
    await front.goto('about:blank')
    await front.bringToFront()
    await sleep(800)
    const vis = await page.evaluate(() => document.visibilityState)
    if (vis !== 'hidden' || hold.count() < 1) {
      check(`S6（需要页面处于后台且有在途请求：visibilityState=${vis}，在途 ${hold.count()}；跳过）`, true)
    } else {
      await sleep(4500)
      bumpSw()
      await triggerUpdate(page)
      await sleep(8000)
      check('S6 后台 + 请求在途：不重载', loads() === 1, `loads=${loads()}`)
      hold.release()
      check('S6 放行后后台直接重载', await waitLoads(loads, 2, 8000), `loads=${loads()}`)
    }
    await ctx.close()
  }
} catch (e) {
  check('脚本执行中断', false, String(e).slice(0, 300))
} finally {
  writeFileSync(SW, swBackup)
  await browser.close()
}

const failed = results.filter((ok) => !ok).length
console.log(`合计 ${results.length} 项，失败 ${failed} 项（sw.js 已恢复）`)
process.exit(failed ? 1 : 0)
