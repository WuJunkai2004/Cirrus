// 一次性诊断：外壳布局 / 三行头部 / 侧栏固定 / 颜色标签 / 透明度（需后端 13900 运行）
// 产出 verify-ui-*.png（未 gitignore，提交时别带上）；控制台输出关键几何与断言。
// 无头浏览器使用全新临时 profile，不会污染用户本机的 localStorage。
import puppeteer from 'puppeteer-core'
import { existsSync } from 'node:fs'

const CHROME_PATHS = [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
]
const executablePath = process.env.CHROME_PATH ?? CHROME_PATHS.find((p) => existsSync(p))
const DIR = process.env.CIRRUS_DIR ?? '/手机图片'
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const browser = await puppeteer.launch({ executablePath, headless: true, args: ['--no-sandbox'] })
const page = await browser.newPage()
await page.setViewport({ width: 1600, height: 1000 })

const errors = []
page.on('pageerror', (e) => errors.push('pageerror: ' + e.message))
page.on('console', (m) => {
  if (m.type() === 'error' && !m.text().includes('ERR_CONNECTION_CLOSED')) errors.push(m.text())
})

/** 在页面上下文执行：注入 pinia / ui / tabs / settings，arg 为 JSON 参数 */
function inPage(fn, arg) {
  const src = `const pinia = document.querySelector('#app').__vue_app__.config.globalProperties.$pinia;
const ctx = { pinia, ui: pinia._s.get('ui'), tabs: pinia._s.get('tabs'), settings: pinia._s.get('settings') };
return (${fn.toString()})(arg, ctx);`
  return page.evaluate(new Function('arg', src), arg)
}

/** 当前标签第一个窗格的视图状态 */
function leaf0() {
  return inPage(() => {
    const tab = ctx.tabs.activeTab
    let n = tab.pane
    while (n.type === 'split') n = n.children[0]
    return { tabId: tab.id, viewId: n.view.id }
  })
}

const rect = (el) => {
  if (!el) return null
  const b = el.getBoundingClientRect()
  return { x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.width), h: Math.round(b.height) }
}

const results = []
const check = (name, ok, detail = '') => {
  results.push({ name, ok })
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}

try {
  await page.goto('http://127.0.0.1:13900/', { waitUntil: 'networkidle2', timeout: 30000 })
  await sleep(800)
  const storeNames = await inPage(() => [...ctx.pinia._s.keys()])
  console.log('stores:', storeNames.join(', '))

  await inPage(
    (dir) => {
      ctx.ui.go('files')
      const tab = ctx.tabs.addTab(dir)
      ctx.tabs.activateTab(tab.id)
    },
    DIR,
  )
  await sleep(4500)
  const { viewId } = await leaf0()

  // ---------- 1) 外壳几何 ----------
  const geom = await page.evaluate(() => {
    const pane = document.querySelector('[data-file-item]')?.closest('.outline-none')
    return {
      aside: rect(document.querySelector('aside')),
      strip: rect(document.querySelector('.tab-pill')?.closest('header')),
      paneRows: pane ? [rect(pane.children[0]), rect(pane.children[1])] : null,
      items: document.querySelectorAll('[data-file-item]').length,
      thumbs: [...document.querySelectorAll('.file-item img')].filter((i) => i.naturalWidth > 0).length,
    }
    function rect(el) {
      if (!el) return null
      const b = el.getBoundingClientRect()
      return { x: Math.round(b.x), y: Math.round(b.y), w: Math.round(b.width), h: Math.round(b.height) }
    }
  })
  console.log('几何:', JSON.stringify(geom))
  check('侧栏贴到窗口顶部', geom.aside?.y === 0, `aside.y=${geom.aside?.y}`)
  check('标签条在侧栏右侧、不与侧栏重叠', geom.strip && geom.aside && geom.strip.x >= geom.aside.x + geom.aside.w)
  check('窗格头部为两行（地址行 + 命令栏）', !!geom.paneRows?.[0] && !!geom.paneRows?.[1])
  check('目录条目已渲染', geom.items > 0, `${geom.items} 项`)
  await page.screenshot({ path: 'verify-ui-1-grid.png' })

  // ---------- 2) 文件夹右键菜单 ----------
  const menu = await page.evaluate(() => {
    const el = [...document.querySelectorAll('[data-file-item]')].find((e) => e.title && !/\.[a-z0-9]{2,5}$/i.test(e.dataset.fileItem))
    if (!el) return { opened: false }
    const b = el.getBoundingClientRect()
    el.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: b.x + 24, clientY: b.y + 24 }))
    return { opened: true }
  })
  await sleep(300)
  const menuInfo = await page.evaluate(() => {
    const panel = [...document.querySelectorAll('body > .cirrus-glass-strong')].pop()
    return {
      visible: !!panel,
      text: panel?.innerText?.replace(/\s+/g, ' ').slice(0, 260) ?? '',
      swatches: panel?.querySelectorAll('[data-swatch], button[title][style*="background"]').length ?? 0,
    }
  })
  console.log('右键菜单:', JSON.stringify(menuInfo))
  check('文件夹右键菜单可打开', menu.opened && menuInfo.visible)
  check('菜单含「固定到侧边栏」', menuInfo.text.includes('侧边栏'))
  check('菜单含颜色行', menuInfo.swatches > 0 || menuInfo.text.includes('颜色'), `swatches=${menuInfo.swatches}`)
  await page.screenshot({ path: 'verify-ui-2-menu.png' })
  await page.keyboard.press('Escape')
  await sleep(200)

  // ---------- 3) 颜色标签 + 固定到侧边栏（经 store 写入） ----------
  const dirNames = await inPage(
    async (dir) => {
      const r = await fetch('/api/files/list?path=' + encodeURIComponent(dir) + '&page_size=500')
      return (await r.json()).items.filter((i) => i.kind === 'dir').map((i) => i.name)
    },
    DIR,
  )
  const applied = await inPage(
    ({ dir, names }) => {
      const out = { labels: null, pins: null, keys: ['red', 'blue', 'green'] }
      const labels = [...ctx.pinia._s.values()].find((s) => s.$id === 'labels')
      const pins = [...ctx.pinia._s.values()].find((s) => s.$id === 'pins')
      if (labels) {
        out.labels = names.slice(0, 3).map((n, i) => (labels.set(`${dir}/${n}`, out.keys[i]), out.keys[i]))
      }
      if (pins) {
        out.pins = names.slice(0, 2).map((n) => (pins.add(`${dir}/${n}`), n))
      }
      return out
    },
    { dir: DIR, names: dirNames },
  )
  console.log('标签/固定:', JSON.stringify(applied))
  await sleep(500)
  const tinted = await page.evaluate(() => document.querySelectorAll('.file-item svg[style*="color"]').length)
  const pinned = await page.evaluate(() => document.querySelector('aside')?.innerText ?? '')
  check('文件夹图标按标签着色', tinted >= 1, `${tinted} 个着色图标`)
  check('侧栏出现已固定的文件夹', applied.pins ? applied.pins.every((n) => pinned.includes(n)) : false)
  await page.screenshot({ path: 'verify-ui-3-labels-pins.png' })

  // ---------- 4) 列表视图 ----------
  await inPage((vid) => ctx.tabs.setViewMode(vid, 'list'), viewId)
  await sleep(700)
  const listTinted = await page.evaluate(() => document.querySelectorAll('.file-item svg[style*="color"]').length)
  check('列表视图同样着色', listTinted >= 1, `${listTinted} 个`)
  await page.screenshot({ path: 'verify-ui-4-list.png' })

  // ---------- 5) 分屏（向右）----------
  await inPage((vid) => ctx.tabs.splitPane(ctx.tabs.activeTab.id, vid, 'h'), viewId)
  await sleep(3500)
  const panes = await page.evaluate(() => document.querySelectorAll('[data-file-item]').length)
  check('分屏后两个窗格都有内容', panes > 0, `${panes} 项`)
  await page.screenshot({ path: 'verify-ui-5-split.png' })
  await inPage(() => {
    const tab = ctx.tabs.activeTab
    const leaves = []
    const walk = (n) => (n.type === 'leaf' ? leaves.push(n.view.id) : n.children.forEach(walk))
    walk(tab.pane)
    ctx.tabs.closePane(tab.id, leaves[leaves.length - 1])
  })
  await sleep(500)
  await inPage((vid) => ctx.tabs.setViewMode(vid, 'grid'), viewId)
  await sleep(500)

  // ---------- 6) 侧栏折叠 ----------
  await inPage(() => ctx.settings.toggleSidebar())
  await sleep(500)
  const collapsed = await page.evaluate(() => document.querySelector('aside')?.getBoundingClientRect().width)
  check('侧栏可折叠', collapsed < 80, `width=${Math.round(collapsed)}`)
  await page.screenshot({ path: 'verify-ui-6-collapsed.png' })
  await inPage(() => ctx.settings.toggleSidebar())
  await sleep(400)

  // ---------- 7) 透明度 ----------
  await inPage(() => ctx.settings.setTransparency(55))
  await sleep(300)
  const alpha = await page.evaluate(() => document.documentElement.style.getPropertyValue('--app-glass-alpha'))
  check('透明度写入 CSS 变量', alpha.trim() === '45%', `--app-glass-alpha=${alpha}`)
  await page.screenshot({ path: 'verify-ui-7-transparent.png' })
  await inPage(() => ctx.settings.setTransparency(20))

  // ---------- 8) 设置页 ----------
  await inPage(() => ctx.ui.go('settings'))
  await sleep(800)
  const settingsText = await page.evaluate(() => document.body.innerText)
  check('设置页出现透明度滑杆', settingsText.includes('透明度'))
  await page.screenshot({ path: 'verify-ui-8-settings.png' })

  // ---------- 9) 深色主题下的文件视图 ----------
  await inPage(() => {
    ctx.settings.setMode('dark')
    ctx.ui.go('files')
  })
  await sleep(2500)
  await page.screenshot({ path: 'verify-ui-9-dark.png' })
} catch (e) {
  console.error('脚本异常:', e)
  await page.screenshot({ path: 'verify-ui-error.png' }).catch(() => {})
}

if (errors.length) console.log('页面错误:\n  ' + errors.slice(0, 15).join('\n  '))
const failed = results.filter((r) => !r.ok)
console.log(`\n合计 ${results.length} 项，失败 ${failed.length} 项${failed.length ? '：' + failed.map((f) => f.name).join('；') : ''}`)
await browser.close()
process.exit(failed.length ? 1 : 0)
