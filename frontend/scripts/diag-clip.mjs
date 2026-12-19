// 一次性端到端：Explorer 式内部剪贴板（Ctrl+C 复制 → 跨目录 Ctrl+V 粘贴；Ctrl+X 回源目录应被拒绝）
// 会对真实云端产生副作用，但**全部落在专用测试目录 /cirrus-test/ 里**（没有就建一个）：样本文件是自己造的
// 小文件（第一次运行时传进去，之后复用），绝不从用户的真实目录里挑文件来复制；临时目录结束时删除，
// 并把自己的回收站条目彻底删掉。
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
/** 专用测试目录：所有写操作只落在这里，用户的真实目录一律不碰 */
const SRC = '/cirrus-test'
const TMP = `${SRC}/cirrus-剪贴板测试-${Date.now().toString(36)}`
const TMP_NAME = TMP.slice(TMP.lastIndexOf('/') + 1)
/** 样本文件：自己造的小文件，传进测试目录后留在那里复用 */
const SAMPLE = 'cirrus-clip-sample.bin'
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const browser = await puppeteer.launch({ executablePath, headless: true, args: ['--no-sandbox'] })
const page = await browser.newPage()
await page.setViewport({ width: 1400, height: 900 })
const toasts = []
await page.exposeFunction('__toast', (m) => toasts.push(m))
const results = []
let files = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}
/** 真实鼠标点击条目：程序化 el.click() 不会把焦点移到窗格上 */
async function clickItem(name) {
  const c = await page.evaluate((n) => {
    const r = document.querySelector(`[data-file-item="${CSS.escape(n)}"]`).getBoundingClientRect()
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 }
  }, name)
  await page.mouse.click(c.x, c.y)
}

const ev = (fn, arg) =>
  page.evaluate(
    new Function(
      'arg',
      `const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia;
const tab = pinia._s.get('tabs').activeTab; let n = tab.pane; while (n.type === 'split') n = n.children[0];
return (${fn.toString()})(arg, { tabs: pinia._s.get('tabs'), clip: pinia._s.get('clip'), viewId: n.view.id });`
    ),
    arg
  )

try {
  await page.goto('http://127.0.0.1:13900/', { waitUntil: 'networkidle2', timeout: 30000 })
  await sleep(600)
  // 记录 toast 文案
  await page.evaluate(() => {
    const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
    const toast = pinia._s.get('toast')
    const orig = toast.push.bind(toast)
    toast.push = (kind, message, timeout) => (window.__toast(message), orig(kind, message, timeout))
  })
  // 测试目录没有就建（已存在时后端回 409，忽略）
  await page.evaluate(
    (p) =>
      fetch('/api/files/mkdir', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path: p }),
      }).then((x) => x.status),
    SRC
  )
  await page.evaluate((dir) => {
    const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia
    const tabs = pinia._s.get('tabs')
    tabs.activateTab(tabs.addTab('files', dir).id)
  }, SRC)
  await sleep(4000)

  // 样本文件不在就自己传一个（走粘贴上传路径，不碰用户的真实文件），等它出现在测试目录里
  let smallest = null
  for (let i = 0; i < 40 && !smallest; i++) {
    const listing = await page.evaluate(
      (p) => fetch('/api/files/list?path=' + encodeURIComponent(p) + '&page_size=500').then((r) => r.json()),
      SRC
    )
    files = listing.items.filter((it) => it.kind === 'file')
    smallest = files.find((it) => it.name === SAMPLE) ?? null
    if (!smallest && i === 0) {
      await page.evaluate((name) => {
        const root = document.querySelector('[data-pane-root]')
        root.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
        root.focus()
        const dt = new DataTransfer()
        dt.items.add(new File([new Uint8Array(64 * 1024)], name, { type: 'application/octet-stream' }))
        root.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }))
      }, SAMPLE)
    }
    if (!smallest) await sleep(2000)
  }
  if (!smallest) throw new Error(`样本文件没能传进 ${SRC}：${SAMPLE}`)
  console.log('样本文件:', smallest.name, smallest.size, 'bytes | 测试目录文件数', files.length)
  await sleep(1500) // 上传收尾后的目录刷新让条目上屏

  // 1) 选中并 Ctrl+C
  await clickItem(smallest.name)
  await sleep(200)
  await page.keyboard.down('Control')
  await page.keyboard.press('KeyC')
  await page.keyboard.up('Control')
  await sleep(300)
  const clipAfterCopy = await ev((_, { clip }) => JSON.parse(JSON.stringify(clip.payload ?? null)))
  check(
    'Ctrl+C 后内部剪贴板有内容',
    clipAfterCopy?.op === 'copy' && clipAfterCopy.names.includes(smallest.name),
    JSON.stringify(clipAfterCopy)
  )

  // 2) 新建临时目录并导航过去
  await page.evaluate(
    (p) =>
      fetch('/api/files/mkdir', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path: p }),
      }),
    TMP
  )
  await ev((p, { tabs, viewId }) => tabs.navigate(viewId, p), TMP)
  await sleep(3500)
  const pasteBtn = await page.evaluate(() => {
    const b = [...document.querySelectorAll('button')].find((x) => x.title?.startsWith('粘贴'))
    return b ? { disabled: b.disabled, title: b.title } : null
  })
  check('目标目录里「粘贴」按钮可用', pasteBtn && !pasteBtn.disabled, JSON.stringify(pasteBtn))

  // 3) Ctrl+V（无头环境不会派发系统 paste 事件 → 走 keydown 兜底路径）
  toasts.length = 0
  await page.keyboard.down('Control')
  await page.keyboard.press('KeyV')
  await page.keyboard.up('Control')
  await sleep(5000)
  const tmpListing = await page.evaluate(
    (p) => fetch('/api/files/list?path=' + encodeURIComponent(p) + '&page_size=500').then((r) => r.json()),
    TMP
  )
  const copied = tmpListing.items.find((i) => i.name === smallest.name)
  check('Ctrl+V 后文件出现在目标目录', !!copied, `${tmpListing.items.length} 项`)
  check('copy 粘贴后剪贴板保留（可继续粘贴）', await ev((_, { clip }) => clip.has))

  // 4) 在目标目录对副本 Ctrl+X，再原目录 Ctrl+V → 应被拒绝
  await clickItem(smallest.name)
  await sleep(200)
  await page.keyboard.down('Control')
  await page.keyboard.press('KeyX')
  await page.keyboard.up('Control')
  await sleep(400)
  const cutCls = await page.evaluate(
    (name) => document.querySelector(`[data-file-item="${CSS.escape(name)}"]`).classList.contains('cut'),
    smallest.name
  )
  check('Ctrl+X 后条目半透明（cut 类）', cutCls)
  toasts.length = 0
  await page.keyboard.down('Control')
  await page.keyboard.press('KeyV')
  await page.keyboard.up('Control')
  await sleep(1500)
  const stillOne = await page.evaluate(
    async (p) =>
      (await (await fetch('/api/files/list?path=' + encodeURIComponent(p) + '&page_size=500')).json()).items.length,
    TMP
  )
  check('剪切回源目录被拒绝，不产生副本', stillOne === 1, `${stillOne} 项；提示：${toasts.join(' / ')}`)
  await page.keyboard.press('Escape')
} catch (e) {
  console.error('脚本异常:', e)
} finally {
  // 清理：删除临时目录（移入云盘回收站），再把自己的回收站条目按「id + 完整名字 + 是目录」彻底删掉
  const r = await page.evaluate(
    (p) =>
      fetch('/api/files/delete', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ path: p, recursive: true }),
      }).then((x) => x.status),
    TMP
  )
  await sleep(2500)
  const purged = await page.evaluate(async (name) => {
    // 云端的回收站列表可能滞后，最多等 60 秒；只认「名字精确等于 + 是目录」的条目
    for (let i = 0; i < 12; i++) {
      let cursor = null
      for (let page = 0; page < 20; page++) {
        const q = cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''
        const r = await fetch(`/api/recycle?limit=100${q}`).then((x) => x.json())
        const hit = (r.items ?? []).find((x) => x.name === name && x.is_dir === true)
        if (hit)
          return (
            await fetch('/api/recycle/delete', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ ids: [hit.id] }),
            })
          ).status
        cursor = r.next_cursor
        if (!cursor) break
      }
      await new Promise((res) => setTimeout(res, 5000))
    }
    return null
  }, TMP_NAME)
  const after = await page.evaluate(async (src) => {
    const root = await (await fetch('/api/files/list?path=' + encodeURIComponent(src) + '&page_size=500')).json()
    return {
      files: root.items.filter((i) => i.kind === 'file').length,
      tmpLeft: root.items.some((i) => i.name.startsWith('cirrus-剪贴板测试')),
    }
  }, SRC)
  console.log(
    `清理：删除临时目录 ${r}；回收站条目彻底删除 ${purged ?? '未找到'}；来源目录文件数 ${after.files}，临时目录残留：${after.tmpLeft}`
  )
  check('测试数据已清理', r === 200 && !after.tmpLeft && after.files === files.length)
  await browser.close()
}
console.log(`\n合计 ${results.length} 项，失败 ${results.filter((r) => !r).length} 项`)
process.exit(results.every(Boolean) ? 0 : 1)
