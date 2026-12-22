// 一次性端到端：上传完成后文件视图自动刷新（真服务 13900 + 无头 Chrome）。
// 写操作只落在专用测试目录里的自建临时目录 /cirrus-test/cirrus-refresh-<随机>/（两个小文件；专用测试目录
// 没有就建一个）；结束后删除该临时目录，
// 并在回收站里按「id + 完整名字」双重匹配把自己的条目彻底删除。绝不清空回收站、不做模糊批删。
// 覆盖两个入口：合成粘贴（multipart，两步：先 begin 登记带 sha256 再流式发数据）与本机路径上传（直接打开
// 确认弹窗，不碰系统选择器，不经 begin）。A 的样本是每次运行都唯一的随机字节：固定全零样本会命中云端
// 秒传，「请求返回→云端完成」的观察窗口塌掉，完成前的几条负向断言就没有非空窗口可看。
// 断言的是时机：云端上传完成之前没有提示也没有刷新；完成之后自动重新请求目录、文件出现在
// 视图里，且只刷新一次、传输列表里只有一行。
// 前置：调试服务运行在 13900 且已登录（debug 构建直接读磁盘上的 dist，改完前端构建即可）。
import { existsSync, unlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import puppeteer from 'puppeteer-core'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const TS = Date.now().toString(36)
const TMP = `/cirrus-test/cirrus-refresh-${TS}`
const TMP_BASE = TMP.slice(TMP.lastIndexOf('/') + 1)
const PASTE_NAME = `cirrus-paste-${TS}.bin`
const LOCAL_NAME = `cirrus-local-${TS}.bin`
const LOCAL_FILE = join(tmpdir(), LOCAL_NAME)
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
const api = async (method, path, body) => {
  const res = await fetch(API + path, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(180_000),
  })
  let json = null
  try {
    json = await res.json()
  } catch {
    /* 非 JSON */
  }
  return { status: res.status, json }
}

/** 按游标翻完整个回收站，返回名字精确等于 name 的条目（找不到返回 null） */
const findInRecycle = async (name) => {
  let cursor = null
  for (let i = 0; i < 20; i++) {
    const q = cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''
    const r = await api('GET', `/api/recycle?limit=100${q}`)
    if (r.status !== 200) throw new Error(`GET /api/recycle 失败：${r.status}`)
    // 回收站里的条目名不带路径，按 basename 精确匹配
    const hit = (r.json?.items ?? []).find((x) => x.name === name)
    if (hit) return hit
    cursor = r.json?.next_cursor
    if (!cursor) return null
  }
  return null
}
/** 云端列表 / 回收站可能滞后：轮询直到出现（超时返回 null） */
const waitInRecycle = async (name, timeoutMs = 60_000) => {
  const t0 = Date.now()
  while (Date.now() - t0 < timeoutMs) {
    const hit = await findInRecycle(name)
    if (hit) return hit
    await sleep(2000)
  }
  return null
}

let browser = null
let created = false
try {
  const info = await api('GET', '/api/system/info')
  if (info.status !== 200 || info.json?.logged_in !== true) {
    console.error(`前置不满足：/api/system/info → ${info.status}，未登录或服务不在线`)
    process.exit(2)
  }
  writeFileSync(LOCAL_FILE, Buffer.alloc(1024 * 1024, 7))

  // ---------- 准备：专用测试目录（没有就建，已存在时后端回 409、忽略）+ 自建的临时目录 ----------
  await api('POST', '/api/files/mkdir', { path: '/cirrus-test' })
  const mk = await api('POST', '/api/files/mkdir', { path: TMP })
  check('创建云端临时目录', mk.status === 200, `${mk.status} ${mk.json?.message ?? ''}`)
  created = mk.status === 200

  browser = await puppeteer.launch({ executablePath, headless: true, args: ['--no-sandbox'] })
  const ctx = await browser.createBrowserContext()
  const page = await ctx.newPage()
  await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
  page.on('pageerror', (e) => check('页面没有未捕获的异常', false, String(e).slice(0, 160)))

  const listReq = [] // 当前目录的列表请求时间
  const uploadResp = [] // 上传接口的响应时间
  const beginReqs = [] // 登记请求（POST /api/upload/begin）的清单
  page.on('request', (req) => {
    const u = new URL(req.url())
    if (u.pathname === '/api/files/list' && (u.searchParams.get('path') ?? '/') === TMP) listReq.push(Date.now())
    if (req.method() === 'POST' && u.pathname === '/api/upload/begin') {
      let files = null
      try {
        files = JSON.parse(req.postData() ?? 'null')?.files ?? null
      } catch {
        /* 形状不对就留 null */
      }
      beginReqs.push({ t: Date.now(), files })
    }
  })
  page.on('response', (res) => {
    const p = new URL(res.url()).pathname
    if (p === '/api/upload' || p === '/api/upload/local') uploadResp.push({ t: Date.now(), status: res.status() })
  })

  await page.goto(API + '/', { waitUntil: 'networkidle2', timeout: 60000 })
  await page.waitForSelector('[data-pane-root]', { timeout: 30000 })
  // 提示计数：记录每个新增的提示元素（按元素去重）
  await page.evaluate(() => {
    window.__toasts = []
    const seen = new WeakSet()
    const rx = /上传完成|上传失败|已提交/
    new MutationObserver((ms) => {
      for (const m of ms) {
        for (const n of m.addedNodes) {
          if (!(n instanceof Element)) continue
          for (const el of [n, ...n.querySelectorAll('*')]) {
            if (seen.has(el)) continue
            const own = [...el.childNodes]
              .filter((c) => c.nodeType === 3)
              .map((c) => c.textContent)
              .join('')
              .trim()
            if (!own) continue
            seen.add(el)
            if (rx.test(own) && own.length < 100) window.__toasts.push({ t: Date.now(), text: own })
          }
        }
      }
    }).observe(document.body, { childList: true, subtree: true })
  })
  // 进入临时目录（第一个标签的唯一窗格）
  await page.evaluate((dir) => {
    const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
    const tabs = pinia._s.get('tabs')
    const view = tabs.tabs[0].pane.view
    tabs.navigate(view.id, dir)
  }, TMP)
  await sleep(2500)
  const settle = Date.now()

  const probe = (name) =>
    page.evaluate((n) => {
      const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
      const tr = pinia._s.get('transfer')
      const rows = tr.tasks
        .filter((t) => t.name === n)
        .map((r) => ({ id: r.id, status: r.status, done: r.done, failed: r.failed, note: r.note ?? null }))
      const root = document.querySelector('[data-pane-root]')
      return {
        rows,
        localRows: tr.tasks.filter((t) => t.id.startsWith('local-')).length,
        visible: root ? root.innerText.includes(n) : false,
        toasts: window.__toasts,
      }
    }, name)

  /** 跑一次上传并记录时间线，直到任务终态后再观察 1.5 秒 */
  async function timeline(name, kick, maxMs = 180_000) {
    const t0 = Date.now()
    await kick()
    let tDone = null
    let tVisible = null
    let visibleBeforeDone = false
    let final = null
    const rowCount = new Set()
    while (Date.now() - t0 < maxMs) {
      const p = await probe(name)
      rowCount.add(p.rows.length)
      if (p.visible) {
        if (tVisible === null) tVisible = Date.now()
        if (tDone === null) visibleBeforeDone = true
      }
      const end = p.rows.find((r) => r.done || r.failed)
      if (end && tDone === null) {
        tDone = Date.now()
        final = end
      }
      if (tDone !== null && tVisible !== null && Date.now() - tDone > 1500) break
      if (tDone !== null && Date.now() - tDone > 6000) break
      await sleep(100)
    }
    const p = await probe(name)
    const resp = uploadResp.find((r) => r.t >= t0) ?? null
    const begin = beginReqs.find((r) => r.t >= t0) ?? null
    // 备注从最新一轮的终态行取（终态事件先到、note 可能随后才补上）
    const fin = p.rows.find((r) => r.done || r.failed) ?? p.rows[0] ?? null
    // 交接发生在响应到达的那一刻：之后就不该再有本地行（留 300ms 余量给轮询粒度）
    const localAfterResp = resp ? (await probe(name)).localRows : 0
    const before = listReq.filter((t) => t > settle && (tDone === null || t < tDone)).length
    const after = tDone === null ? [] : listReq.filter((t) => t >= tDone)
    const toasts = p.toasts.filter((x) => x.t >= t0)
    return {
      t0,
      resp,
      tDone,
      tVisible,
      visibleBeforeDone,
      final,
      before,
      after,
      toasts,
      rowCount: [...rowCount],
      localAfterResp,
      rows: p.rows,
      begin,
      note: fin?.note ?? null,
    }
  }

  const report = (tag, s) => {
    const f = (a, b) => (a === null || b === undefined || b === null ? '-' : `${((b - a) / 1000).toFixed(2)}s`)
    const sha = s.begin?.files?.[0]?.sha256
    const shaTxt = s.begin === null ? '无（没有 begin 请求）' : sha ? `有 ${sha}` : '无'
    console.log(
      `  [${tag}] 请求返回→云端完成 ${f(s.resp?.t ?? null, s.tDone)}；云端完成→提示 ${f(s.tDone, s.toasts.find((x) => /上传完成|上传失败/.test(x.text))?.t ?? null)}；` +
        `云端完成→目录重新请求 ${f(s.tDone, s.after[0] ?? null)}；云端完成→文件出现在视图 ${f(s.tDone, s.tVisible)}；` +
        `登记 sha256=${shaTxt}；备注=${s.note ?? '-'}`
    )
  }

  // ---------- A. 粘贴上传（multipart）----------
  console.log('[A 粘贴上传]')
  const A = await timeline(PASTE_NAME, () =>
    page.evaluate((n) => {
      const root = document.querySelector('[data-pane-root]')
      root.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
      root.focus()
      const dt = new DataTransfer()
      // 随机字节：固定全零样本会被云端按哈希秒传，观察窗口塌掉。crypto.getRandomValues 单次最多 65536 字节
      const buf = new Uint8Array(3 * 1024 * 1024)
      for (let i = 0; i < buf.length; i += 65536) {
        crypto.getRandomValues(buf.subarray(i, Math.min(i + 65536, buf.length)))
      }
      dt.items.add(new File([buf], n, { type: 'application/octet-stream' }))
      root.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }))
    }, PASTE_NAME)
  )
  report('A', A)
  check('A 上传接口返回 200', A.resp?.status === 200, JSON.stringify(A.resp ?? null))
  const aSha = A.begin?.files?.find((f) => f && typeof f.sha256 === 'string')?.sha256
  check(
    'A 登记请求带 64 位十六进制的 sha256',
    /^[0-9a-f]{64}$/.test(aSha ?? ''),
    JSON.stringify(A.begin?.files ?? null)
  )
  check('A 云端任务成功结束', A.final?.done === true && A.final.status === 'finished', JSON.stringify(A.final))
  check(
    'A 一次上传在传输列表里始终只有一行',
    A.rowCount.length === 1 && A.rowCount[0] === 1,
    `行数集合 ${JSON.stringify(A.rowCount)}`
  )
  check('A 请求返回后没有残留的本地行', A.localAfterResp === 0, `${A.localAfterResp} 行`)
  const cloudTook = A.resp && A.tDone ? A.tDone - A.resp.t : 0
  check('A 云端上传有可观察的时长（≥ 300ms）', cloudTook >= 300, `${cloudTook}ms`)
  const aToastBeforeDone = A.toasts.filter((x) => A.tDone === null || x.t < A.tDone)
  check(
    'A 云端完成之前没有任何「上传完成 / 已提交」提示',
    aToastBeforeDone.length === 0,
    JSON.stringify(aToastBeforeDone)
  )
  check('A 云端完成之前没有多余的目录请求', A.before === 0, `${A.before} 次`)
  check(
    'A 完成后 1.5 秒内重新请求了当前目录',
    A.after.length >= 1 && A.after[0] - A.tDone <= 1500,
    JSON.stringify(A.after.map((t) => t - A.tDone))
  )
  check(
    'A 完成后文件自动出现在文件视图（没有手动刷新）',
    A.tVisible !== null && A.tVisible >= A.tDone && A.tVisible - A.tDone <= 3000
  )
  check('A 完成前文件没有提前出现', !A.visibleBeforeDone)
  const aDone = A.toasts.filter((x) => x.text.startsWith('上传完成'))
  const aFail = A.toasts.filter((x) => x.text.startsWith('上传失败'))
  check(
    'A「上传完成」提示恰一次、没有失败提示',
    aDone.length === 1 && aFail.length === 0,
    JSON.stringify(A.toasts.map((x) => x.text))
  )

  // ---------- B. 本机路径上传（直接打开确认弹窗，不碰系统选择器）----------
  console.log('[B 本机路径上传]')
  const B = await timeline(LOCAL_NAME, async () => {
    await page.evaluate(
      ({ path, dir }) => {
        const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
        pinia._s.get('dialogs').open({ kind: 'uploadLocal', localPaths: [path], remoteDir: dir })
      },
      { path: LOCAL_FILE, dir: TMP }
    )
    await page.waitForFunction(
      () => [...document.querySelectorAll('h2')].some((h) => h.textContent.trim() === '上传本机文件'),
      { timeout: 10000 }
    )
    await page.evaluate(() => {
      const h2 = [...document.querySelectorAll('h2')].find((h) => h.textContent.trim() === '上传本机文件')
      const btn = [...h2.closest('.cirrus-glass-strong').querySelectorAll('button')].find(
        (b) => b.textContent.trim() === '上传'
      )
      btn.click()
    })
  })
  report('B', B)
  check('B 上传接口返回 200', B.resp?.status === 200, JSON.stringify(B.resp ?? null))
  check('B 云端任务成功结束', B.final?.done === true && B.final.status === 'finished', JSON.stringify(B.final))
  // 本机路径上传没有本地行：任务行到请求返回才出现，0 → 1 是正常的；从没超过 1 行、最后恰好 1 行
  check(
    'B 一次上传在传输列表里从没超过一行、最后恰好一行',
    B.rowCount.every((n) => n <= 1) && B.rows.length === 1,
    `行数集合 ${JSON.stringify(B.rowCount)}`
  )
  const bToastBeforeDone = B.toasts.filter((x) => B.tDone === null || x.t < B.tDone)
  check(
    'B 云端完成之前没有任何「上传完成 / 已提交」提示',
    bToastBeforeDone.length === 0,
    JSON.stringify(bToastBeforeDone)
  )
  check(
    'B 完成后 1.5 秒内重新请求了当前目录',
    B.after.length >= 1 && B.after[0] - B.tDone <= 1500,
    JSON.stringify(B.after.map((t) => t - B.tDone))
  )
  check(
    'B 完成后文件自动出现在文件视图（没有手动刷新）',
    B.tVisible !== null && B.tVisible >= B.tDone && B.tVisible - B.tDone <= 3000
  )
  const bDone = B.toasts.filter((x) => x.text.startsWith('上传完成'))
  const bSubmit = B.toasts.filter((x) => x.text.startsWith('已提交'))
  check(
    'B「上传完成」提示恰一次、没有「已提交」提示',
    bDone.length === 1 && bSubmit.length === 0,
    JSON.stringify(B.toasts.map((x) => x.text))
  )

  // 稳定性：再等 3 秒，确认没有迟到的重复提示
  await sleep(3000)
  const fin = await probe(PASTE_NAME)
  const late = fin.toasts.filter((x) => x.t > (B.tDone ?? 0) + 1500)
  check('收尾后没有迟到的重复提示', late.length === 0, JSON.stringify(late))
  const both = await page.evaluate(
    (a, b) => {
      const root = document.querySelector('[data-pane-root]')
      return root.innerText.includes(a) && root.innerText.includes(b)
    },
    PASTE_NAME,
    LOCAL_NAME
  )
  check('两个文件都在当前目录的视图里', both)
  await ctx.close()
} catch (e) {
  check('脚本执行中断', false, String(e).slice(0, 300))
} finally {
  await browser?.close().catch(() => {})
  if (existsSync(LOCAL_FILE)) unlinkSync(LOCAL_FILE)
  // ---------- 清理：删自建目录，并把自己的回收站条目按「id + 完整名字」彻底删除 ----------
  if (created) {
    try {
      const del = await api('POST', '/api/files/delete', { path: TMP, recursive: true })
      console.log(`清理：删除临时目录 ${del.status} ${del.json?.message ?? ''}`)
      const hit = await waitInRecycle(TMP_BASE, 60_000)
      if (hit && hit.name === TMP_BASE && hit.is_dir === true) {
        const purge = await api('POST', '/api/recycle/delete', { ids: [hit.id] })
        console.log(`清理：回收站条目彻底删除 ${purge.status}`)
      } else {
        console.log(`清理：回收站里没等到自己的条目（${hit ? '形态不符，未删除' : '未找到'}），临时目录名 ${TMP_BASE}`)
      }
    } catch (e) {
      console.log(`清理出错：${String(e).slice(0, 200)}；临时目录名 ${TMP_BASE}`)
    }
  }
}

const failed = results.filter((ok) => !ok).length
console.log(`合计 ${results.length} 项，失败 ${failed} 项`)
process.exit(failed ? 1 : 0)
