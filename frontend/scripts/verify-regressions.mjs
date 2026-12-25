// 无头回归十三节：「选择云端文件夹」对话框 + 侧栏固定项高亮 + 传输进度显示 +
// 叠放弹窗的 Esc + 上传后自动刷新 + 排序菜单（两级 + 类型）+ 图片页与回收站页 +
// 账号管理 + 远程访问设置 + 远程会话隐藏本机入口（末两节在 verify-regressions-remote.mjs，
// 分别设了 CIRRUS_VERIFY_REMOTE_BASE / CIRRUS_VERIFY_ACCOUNT_BASE 才跑）。
// 由 verify.mjs 在原有各节之后调用（这些检查源自修复界面 bug 时的实测脚本）。
//
// 手法：对页面拦截 /api/files/list，用一棵假目录树应答（延迟可控，用来模拟慢网），
// 不依赖 mock 的数据、也不碰任何真实后端。
//
// 隔离约定（勿破坏）：
// - 每节各开一个独立的隐身上下文（createBrowserContext）：预置的 localStorage 与
//   请求拦截都只活在各自上下文里，节末随上下文一起销毁，不会漏进其他节或下一遍运行；
// - 本模块新产生的截图一律落在临时目录，不进 frontend/verify-*.png。
import { mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
// 第九节（远程会话隐藏本机入口）与第十节（账号会话受限形态）单独成文件：它们需要
// 「主机名不是回环名」的前端地址
import { remoteSection as remoteEntriesSection, accountSessionSection } from './verify-regressions-remote.mjs'

// 页面地址：默认 vite dev(5173)；可用 CIRRUS_VERIFY_BASE 指向别的前端端口（去掉末尾多余的 /）
const BASE = (process.env.CIRRUS_VERIFY_BASE ?? 'http://127.0.0.1:5173').replace(/\/+$/, '')
// 临时截图目录：只在排查失败时看，不进仓库（系统临时目录，不依赖用户名）
const TMP_SHOT_DIR = join(tmpdir(), 'cirrus-verify')
const tmpShot = (name) => {
  mkdirSync(TMP_SHOT_DIR, { recursive: true })
  return resolve(TMP_SHOT_DIR, name)
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

// 两节共用的假目录树。刻意让「与父目录同名」的嵌套路径（如 /手机图片/手机图片、
// /初音/初音）不存在：曾经的 bug 是双击把路径重复拼接成 /A/A/A，
// 断言里靠「没请求过嵌套路径」「对应路径只请求一次」抓它。
const FS = {
  '/': { dirs: ['手机图片', '相册', '文档'], files: ['a.txt', 'b.jpg'] },
  '/手机图片': { dirs: ['初音', '截图'], files: ['p1.jpg'] },
  '/手机图片/初音': { dirs: ['2026'], files: ['x.jpg'] },
  '/手机图片/初音/2026': { dirs: [], files: [] },
  '/手机图片/截图': { dirs: [], files: [] },
  '/相册': { dirs: [], files: [] },
  '/文档': { dirs: ['工作'], files: [] },
  '/文档/工作': { dirs: [], files: [] },
}

// 拦截一页的 /api/files/list：假树应答，其余请求照常放行。
// 拦截只挂在传入的这一页上（页面随隐身上下文销毁），不影响同浏览器的其他页。
function installFakeTree(page) {
  const requests = [] // 每次列表请求的记录 { path, t }，断言用它数「请求了几次 / 请求过哪些路径」
  const hold = new Map() // 指定路径的额外延迟：模拟「某个目录特别慢」
  let delayMs = 300 // 默认延迟：足够让「加载中」状态稳定可见
  page.setRequestInterception(true)
  page.on('request', (req) => {
    const url = new URL(req.url())
    if (url.pathname !== '/api/files/list') return req.continue()
    const p = url.searchParams.get('path') ?? '/'
    requests.push({ path: p, t: Date.now() })
    const dir = FS[p]
    setTimeout(
      () => {
        try {
          if (!dir)
            return req.respond({
              status: 404,
              contentType: 'application/json',
              body: JSON.stringify({ code: 'not_found', message: '文件不存在' }),
            })
          const items = [
            ...dir.dirs.map((name) => ({ name, kind: 'dir', size: 0, modified: '2026-01-01T00:00:00Z' })),
            ...dir.files.map((name) => ({ name, kind: 'file', size: 12, modified: '2026-01-01T00:00:00Z' })),
          ]
          req.respond({
            status: 200,
            contentType: 'application/json',
            body: JSON.stringify({ path: p, total: items.length, items }),
          })
        } catch {
          /* 页面已离开，响应无人接 */
        }
      },
      hold.get(p) ?? delayMs
    )
  })
  return {
    requests,
    setDelay: (ms) => (delayMs = ms),
    setHold: (path, ms) => hold.set(path, ms),
    clearHold: () => hold.clear(),
  }
}

// 真实的双击：两次按下 / 松开（第二次 clickCount: 2）。
// puppeteer 的 click({ clickCount: 2 }) 是单次按下 / 松开，不会产生 dblclick 事件——
// 选择器的「进入」绑在 dblclick 上，手势不对整节都会误报。
async function dblClickAt(page, x, y) {
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.up()
  await sleep(40)
  await page.mouse.down({ clickCount: 2 })
  await page.mouse.up({ clickCount: 2 })
}

const center = async (el) => {
  const b = await el.boundingBox()
  return { x: b.x + b.width / 2, y: b.y + b.height / 2 }
}

// 轮询快照直到 pred 成立；超时把最后一次快照带进报错，方便定位卡在哪一步
async function waitFor(snap, pred, label, timeout = 15000) {
  const end = Date.now() + timeout
  let last
  while (Date.now() < end) {
    last = await snap()
    if (pred(last)) return last
    await sleep(50)
  }
  throw new Error(`等待超时：${label}；最后状态 ${JSON.stringify(last)}`)
}

// 新页面的运行时错误并进 verify.mjs 的 errors（参与最终退出码）；
// pageerror 另报一条 FAIL 检查，失败时在逐项输出里可见。
// opts.ignore4xx：负向校验用例会故意收到 4xx 应答，浏览器把非 2xx 响应当作资源错误打进
// console——这类已知噪音不计入全局失败。
function wireErrors(page, tag, hit, errors, opts = {}) {
  page.on('pageerror', (err) => {
    errors.push(`[pageerror][${tag}] ${String(err.message ?? err).slice(0, 200)}`)
    hit(`${tag}：页面没有未捕获的异常`, false, String(err).slice(0, 160))
  })
  page.on('console', (msg) => {
    if (msg.type() !== 'error') return
    if (opts.ignore4xx && /Failed to load resource.*status of 4\d\d/.test(msg.text())) return
    errors.push(`[console.error][${tag}] ${msg.text()}`)
  })
}

// 独立隐身上下文：localStorage 与请求拦截都随上下文销毁，节与节互不可见
async function withFreshContext(browser, run) {
  const ctx = await browser.createBrowserContext()
  try {
    await run(ctx)
  } finally {
    await ctx.close().catch(() => {})
  }
}

// ---------- 第一节：选择云端文件夹（PickerDialog） ----------
// 曾经的 bug：一行同时挂单击（改路径不刷新）和双击（再拼一次路径），双击一次就把
// 路径拼成 /A/A/A。现在的约定：单击 = 选中（高亮、不发请求、不导航），双击 = 进入
// 一次；加载中旧列表不可点；先发后到的响应丢弃；有选中项时「选择此目录」返回选中
// 的文件夹，否则返回当前目录。
async function pickerSection(browser, check, errors) {
  console.log('—— 回归：选择云端文件夹 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '选择器', hit, errors)
    const fake = installFakeTree(page)
    const { requests } = fake
    const count = (p) => requests.filter((r) => r.path === p).length

    // 读选择器状态：h2 标题 → 所在玻璃卡 → 卡内的面包屑 / 列表 / 底部路径
    const state = () =>
      page.evaluate(() => {
        const h2 = [...document.querySelectorAll('h2')].find((h) => h.textContent.trim() === '选择云端文件夹')
        if (!h2) return { open: false }
        const card = h2.closest('.cirrus-glass-strong')
        const list = card.querySelector('div.h-64')
        return {
          open: true,
          crumbs: [...card.querySelectorAll('.no-scrollbar button')].map((b) => b.textContent.trim()),
          rows: [...list.querySelectorAll('button.menu-item')].map((b) => ({
            name: b.textContent.trim(),
            selected: b.classList.contains('picker-selected'),
          })),
          text: list.textContent.trim(),
          path: card.querySelector('span.font-mono')?.textContent.trim() ?? '',
        }
      })
    const names = (s) => s.rows.map((r) => r.name).join()
    // 界面按拼音排序（zh-Hans-CN）
    const ROOT = '手机图片,文档,相册'

    async function clickButton(text, root = 'button') {
      const handle = await page.evaluateHandle(
        (t, r) => [...document.querySelectorAll(r)].find((b) => b.textContent.trim() === t || b.title === t) ?? null,
        text,
        root
      )
      const el = handle.asElement()
      if (!el) throw new Error(`找不到按钮：${text}`)
      await el.click()
    }

    const rowHandle = async (name) => {
      const h = await page.evaluateHandle(
        (n) =>
          [...document.querySelectorAll('div.h-64 button.menu-item')].find((b) => b.textContent.trim() === n) ?? null,
        name
      )
      const el = h.asElement()
      if (!el) throw new Error(`找不到行：${name}`)
      return el
    }
    const dblClick = async (el) => {
      const c = await center(el)
      await dblClickAt(page, c.x, c.y)
    }

    // 从同步任务编辑器打开选择器（入口：占位符 /备份 输入框旁的按钮）
    async function openPicker() {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await clickButton('同步', 'aside button')
      await clickButton('新建同步任务')
      await page.evaluate(() => {
        const input = document.querySelector('input[placeholder="/备份"]')
        input.parentElement.querySelector('button').click()
      })
      return waitFor(state, (s) => s.open && s.rows.length > 0, '选择器打开并加载')
    }
    const browseAgain = () =>
      page
        .evaluate(() => {
          const input = document.querySelector('input[placeholder="/备份"]')
          input.parentElement.querySelector('button').click()
        })
        .then(() => waitFor(state, (s) => s.open && !s.text.includes('加载中'), '选择器再次打开'))
    const cloudValue = () => page.$eval('input[placeholder="/备份"]', (i) => i.value)
    // 卡片内的面包屑：card 里唯一的 .no-scrollbar 是面包屑条，第一个按钮就是「根目录」
    // （卡片外的标签条也用了 .no-scrollbar 这个类，所以必须先定位到卡片内部）
    const clickFirstCrumb = () =>
      page.evaluate(() => {
        const h2 = [...document.querySelectorAll('h2')].find((h) => h.textContent.trim() === '选择云端文件夹')
        h2.closest('.cirrus-glass-strong').querySelector('.no-scrollbar button').click()
      })

    try {
      // T0 初始
      let s = await openPicker()
      hit('T0 初始列出根目录的子目录（不含文件）', names(s) === ROOT && s.path === '/', `${names(s)} | ${s.path}`)

      // T1 单击 = 选中
      const n0 = requests.length
      await (await rowHandle('手机图片')).click()
      await sleep(150)
      s = await state()
      hit('T1 单击不发请求', requests.length === n0)
      hit('T1 单击有可见高亮', s.rows.find((r) => r.name === '手机图片')?.selected === true)
      hit('T1 单击不导航（面包屑 / 路径不变）', s.crumbs.join() === '根目录' && s.path === '/', s.path)
      await page.screenshot({ path: tmpShot('picker-1-selected.png') })

      // T2 用户的操作：选中后再双击
      await dblClick(await rowHandle('手机图片'))
      s = await waitFor(
        state,
        (s) => s.crumbs.join() === '根目录,手机图片' && !s.text.includes('加载中'),
        '进入手机图片'
      )
      hit(
        'T2 双击进入 /手机图片（不是 /手机图片/手机图片）',
        s.path === '/手机图片' && names(s) === '初音,截图',
        `${s.path} | ${names(s)}`
      )
      hit('T2 /手机图片 只请求一次', count('/手机图片') === 1, `实际 ${count('/手机图片')} 次`)
      hit(
        'T2 没有请求任何嵌套路径',
        !requests.some((r) => r.path.includes('手机图片/手机图片')),
        requests.map((r) => r.path).join(' ')
      )
      hit(
        'T2 进入后选中已清空',
        s.rows.every((r) => !r.selected)
      )

      // T3 慢网 1500ms + 原地连点。连点必须整个落在「加载中」期间：响应一到列表瞬间
      // 渲染，再点就点中新列表第一行、等于又导航一次（实测踩过两次——只查「点之前在
      // 加载中」不够，响应可能落在一次双击的两次按下之间）。两层防护：第二次按下前
      // 复查加载状态；整个连点限时收尾（Node 侧 setTimeout 的 1500ms 渲染点不受机器
      // 负载影响，限时 600ms 留足余量）。
      fake.setDelay(1500)
      const c = await center(await rowHandle('初音'))
      await dblClickAt(page, c.x, c.y)
      await sleep(120)
      s = await state()
      hit('T3 加载中：旧列表已不可点（行不在 DOM）', s.rows.length === 0 && s.text.includes('加载中'), s.text)
      hit('T3 加载中：面包屑立即指向目标', s.crumbs.join() === '根目录,手机图片,初音', s.crumbs.join())
      await page.screenshot({ path: tmpShot('picker-2-loading.png') })
      const stillLoading = async () => (await state()).text.includes('加载中')
      const dblClickWhileLoading = async (x, y) => {
        await page.mouse.move(x, y)
        await page.mouse.down()
        await page.mouse.up()
        if (!(await stillLoading())) return
        await page.mouse.down({ clickCount: 2 })
        await page.mouse.up({ clickCount: 2 })
      }
      const clicksDeadline = Date.now() + 600
      while (Date.now() < clicksDeadline && (await stillLoading())) {
        await dblClickWhileLoading(c.x, c.y)
        await sleep(30)
      }
      s = await waitFor(state, (s) => !s.text.includes('加载中'), '初音加载完成', 10000)
      hit(
        'T3 连点后仍停在 /手机图片/初音',
        s.path === '/手机图片/初音' && names(s) === '2026',
        `${s.path} | ${names(s)}`
      )
      hit('T3 /手机图片/初音 只请求一次', count('/手机图片/初音') === 1, `实际 ${count('/手机图片/初音')} 次`)
      hit(
        'T3 没有请求嵌套路径',
        !requests.some((r) => r.path.includes('初音/初音')),
        requests.map((r) => r.path).join(' ')
      )
      fake.setDelay(300)

      // T4 先发后到：进入 2026（很慢），马上点面包屑「根目录」（60ms 就回），
      // 之后等足 2700ms 让 2026 的慢响应确实送达——界面必须把它丢弃
      fake.setHold('/', 60)
      fake.setHold('/手机图片/初音/2026', 2500)
      const c26 = await center(await rowHandle('2026'))
      await dblClickAt(page, c26.x, c26.y)
      await sleep(250)
      await clickFirstCrumb()
      s = await waitFor(state, (s) => s.crumbs.join() === '根目录' && !s.text.includes('加载中'), '回到根目录')
      await sleep(2700)
      s = await state()
      hit('T4 先发后到的响应被丢弃：仍是根目录列表', names(s) === ROOT && s.path === '/', `${names(s)} | ${s.path}`)
      fake.clearHold()

      // T5 选中 + 选择此目录
      await (await rowHandle('相册')).click()
      await sleep(100)
      await clickButton('选择此目录')
      await sleep(300)
      hit('T5 提交后对话框关闭', !(await state()).open)
      hit('T5 有选中项时返回选中的文件夹', (await cloudValue()) === '/相册', await cloudValue())

      // T6 无选中 → 当前目录
      await browseAgain()
      s = await state()
      hit('T6 再次打开时停在刚选的目录', s.path === '/相册' && s.crumbs.join() === '根目录,相册', s.path)
      await clickButton('选择此目录')
      await sleep(300)
      hit('T6 无选中项时返回当前目录', (await cloudValue()) === '/相册', await cloudValue())

      // T7 行尾箭头单击 = 进入
      await browseAgain()
      await clickFirstCrumb()
      await waitFor(state, (s) => names(s) === ROOT && !s.text.includes('加载中'), '根目录')
      await page.evaluate(() => {
        const row = [...document.querySelectorAll('div.h-64 button.menu-item')].find(
          (b) => b.textContent.trim() === '文档'
        )
        row.querySelector('svg:last-child').dispatchEvent(new MouseEvent('click', { bubbles: true }))
      })
      s = await waitFor(state, (s) => s.crumbs.join() === '根目录,文档' && !s.text.includes('加载中'), '箭头进入文档')
      hit('T7 行尾箭头单击进入 /文档', s.path === '/文档' && names(s) === '工作', s.path)

      // T8 行上回车 = 进入
      await page.evaluate(() => {
        const row = [...document.querySelectorAll('div.h-64 button.menu-item')].find(
          (b) => b.textContent.trim() === '工作'
        )
        row.focus()
      })
      await page.keyboard.press('Enter')
      s = await waitFor(
        state,
        (s) => s.crumbs.join() === '根目录,文档,工作' && !s.text.includes('加载中'),
        '回车进入工作'
      )
      hit('T8 行上回车进入 /文档/工作', s.path === '/文档/工作', s.path)

      // T9 Esc 关闭选择器
      await page.keyboard.press('Escape')
      await sleep(200)
      hit('T9 Esc 关闭选择器', !(await state()).open)
      hit(
        'T9 全程没有请求过不存在的路径',
        requests.every((r) => r.path in FS),
        requests.map((r) => r.path).join(' ')
      )
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('picker-error.png') }).catch(() => {})
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第二节：侧栏固定项高亮（PinnedList） ----------
// 曾经的 bug：固定项「在其子目录下也高亮」。现在的约定：只有窗格路径与固定项完全
// 相等才高亮。
async function pinsSection(browser, check, errors) {
  console.log('—— 回归：侧栏固定项高亮 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '固定项', hit, errors)
    // 预置固定项，只写进本上下文的 localStorage（随上下文销毁）。
    // 同时删掉会话标签：若标签恢复把窗格定位到别的路径，高亮断言就失真了。
    await page.evaluateOnNewDocument(() => {
      localStorage.setItem('cirrus.pins', JSON.stringify(['/手机图片', '/相册']))
      localStorage.removeItem('cirrus.session_tabs')
    })
    const fake = installFakeTree(page)
    fake.setDelay(0) // 高亮断言不依赖慢网，立即应答

    const snap = () =>
      page.evaluate(() => {
        // 地址栏 = 含有「根目录」按钮的那个 .no-scrollbar 容器——标签条也用了
        // .no-scrollbar 这个类，不能按类名直接取第一个。
        const bar = [...document.querySelectorAll('.no-scrollbar')].find((el) =>
          [...el.querySelectorAll('button')].some((b) => b.textContent.trim() === '根目录')
        )
        return {
          pinsActive: [...document.querySelectorAll('aside button.nav-item.active')]
            .map((b) => b.title || b.textContent.trim())
            .filter((t) => t.startsWith('/')),
          crumbs: bar
            ? [...bar.querySelectorAll('button')]
                .map((b) => b.textContent.trim())
                .filter(Boolean)
                .join(' > ')
            : '',
        }
      })
    // 真实的双击（原因见 dblClickAt 的注释）
    const dblClick = async (sel) => {
      const el = await page.$(sel)
      if (!el) throw new Error(`找不到 ${sel}`)
      const c = await center(el)
      await dblClickAt(page, c.x, c.y)
    }
    const clickCrumb = (text) =>
      page.evaluate((t) => {
        // 同 snap()：先按「含根目录按钮」找到地址栏，再点其中的面包屑
        const bar = [...document.querySelectorAll('.no-scrollbar')].find((el) =>
          [...el.querySelectorAll('button')].some((b) => b.textContent.trim() === '根目录')
        )
        ;[...bar.querySelectorAll('button')].find((b) => b.textContent.trim() === t).click()
      }, text)

    try {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, {
        timeout: 30000,
      })
      let s = await snap()
      hit(
        'P1 在根目录：没有固定项高亮',
        s.pinsActive.length === 0 && s.crumbs === '根目录',
        `${s.pinsActive} | ${s.crumbs}`
      )
      await page.click('aside button.nav-item[title="/手机图片"]')
      s = await waitFor(snap, (s) => s.crumbs === '根目录 > 手机图片', '进入手机图片')
      hit('P2 点固定项进入 /手机图片：它高亮', s.pinsActive.join() === '/手机图片', `${s.pinsActive} | ${s.crumbs}`)
      await page.waitForFunction(() => document.querySelector('[data-file-item="初音"]'))
      await dblClick('[data-file-item="初音"]')
      s = await waitFor(snap, (s) => s.crumbs === '根目录 > 手机图片 > 初音', '进入初音')
      await sleep(300)
      s = await snap()
      hit(
        'P3 进入子目录 /手机图片/初音：固定项 /手机图片 不再高亮',
        s.pinsActive.length === 0,
        `${s.pinsActive} | ${s.crumbs}`
      )
      await page.screenshot({ path: tmpShot('pins-in-subdir.png') })
      await clickCrumb('手机图片')
      s = await waitFor(snap, (s) => s.crumbs === '根目录 > 手机图片', '回到手机图片')
      hit('P4 回到 /手机图片 本身：重新高亮', s.pinsActive.join() === '/手机图片', `${s.pinsActive} | ${s.crumbs}`)
      await page.waitForFunction(() => document.querySelector('[data-file-item="截图"]'))
      await dblClick('[data-file-item="截图"]')
      s = await waitFor(snap, (s) => s.crumbs === '根目录 > 手机图片 > 截图', '进入截图')
      hit('P5 另一个子目录 /手机图片/截图：同样不高亮', s.pinsActive.length === 0, `${s.pinsActive}`)
      await clickCrumb('根目录')
      s = await waitFor(snap, (s) => s.crumbs === '根目录', '回到根目录')
      hit('P6 回到根目录：都不高亮', s.pinsActive.length === 0, `${s.pinsActive}`)
      await page.click('aside button.nav-item[title="/相册"]')
      s = await waitFor(snap, (s) => s.crumbs === '根目录 > 相册', '进入相册')
      hit('P7 点另一个固定项：只有它高亮', s.pinsActive.join() === '/相册', `${s.pinsActive}`)
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('pins-error.png') }).catch(() => {})
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第三节：传输进度显示（TransferView / TransferDock） ----------
// 用户反馈「刷新页面后，已完成的传输变成 0%」：刷新后历史任务来自 GET /api/transfers，
// 有的已结束任务 total = 0、processed = 0（如整次没有内容要传的同步）。现在的约定统一
// 走 stores/transfer.ts::transferProgress：已成功结束一律 100%；终态且 total <= 0 不画
// 条、不显示百分比和字节数（保留状态文字 / 备注 / 错误）；失败 / 取消有字节保留实际进度；
// 进行中且总量已出显示实际进度；进行中且总量还没出（保存目录要先列整棵树、下载到本机 /
// 同步「立即运行」要先做计划）是不确定态——条在动（滑动小节）、无百分比无字节、取消
// 按钮照常，总量一到恢复确定态。任务坞右下角的合计胶囊：只累计确定量；全是没确定量的行
// 时画同款滑动小节。
async function transfersSection(browser, check, errors) {
  console.log('—— 回归：传输进度显示 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  const now = Date.now()
  const mk = (id, kind, status, totalBytes, processed, extra = {}) => ({
    id,
    kind,
    name: id,
    target: '',
    total: totalBytes,
    processed,
    confirmed: false,
    status,
    error: null,
    note: null,
    createdAt: now,
    ...extra,
  })

  // 一个任务块（名称 span 的上两级 = 行根）的形状：文本、确定条的内联宽度、
  // 不确定小节（tf-indet / dock-indet）及其动画名、行内取消按钮
  const block = (page, scopeSel, title) =>
    page.evaluate(
      (scopeSel, title) => {
        const scope = scopeSel ? document.querySelector(scopeSel) : document
        if (!scope) return null
        const span = [...scope.querySelectorAll('span[title]')].find(
          (s) => s.title === title && s.textContent.trim() === title
        )
        if (!span) return null
        const el = span.parentElement.parentElement
        const bar = el.querySelector('[style*="width"]')
        const indet = el.querySelector('.tf-indet,.dock-indet')
        return {
          text: el.textContent.replace(/\s+/g, ' ').trim(),
          width: bar ? bar.style.width : null,
          indet: !!indet,
          anim: indet ? getComputedStyle(indet).animationName : '',
          hasCancel: !!el.querySelector('button[title="取消"]'),
        }
      },
      scopeSel,
      title
    )
  async function waitBlock(page, scopeSel, title, timeout = 10000) {
    const end = Date.now() + timeout
    while (Date.now() < end) {
      const b = await block(page, scopeSel, title)
      if (b) return b
      await sleep(50)
    }
    throw new Error(`等待超时：${scopeSel ?? '页面'} 里没找到 ${title}`)
  }

  // 右下角胶囊条（收起态）里的合计条形状：滑动小节（没确定量）或内联宽度的确定条
  const pillBar = (page) =>
    page.evaluate(() => {
      const pill = [...document.querySelectorAll('button')]
        .filter((b) => /个任务|^传输$/.test(b.textContent.trim()))
        .sort((a, b) => b.getBoundingClientRect().y - a.getBoundingClientRect().y)[0]
      if (!pill) return null
      const track = pill.querySelector('div.rounded-full')
      const inner = track?.firstElementChild
      return {
        text: pill.textContent.replace(/\s+/g, ' ').trim(),
        hasTrack: !!track,
        indet: !!inner?.classList.contains('dock-indet'),
        anim: inner ? getComputedStyle(inner).animationName : '',
        width: inner instanceof HTMLElement ? inner.style.width : null,
      }
    })

  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 900, deviceScaleFactor: 1 })
    wireErrors(page, '传输', hit, errors)

    // 与真实后端 /api/transfers 的字段一致；T-done-empty 就是真实账号上存在的那种条目。
    // T-running2 供「取消 / 清空已完成」的行为断言用；T-extra-* 纯粹把列表撑高，
    // 让传输页滚动区真的能滚（列头固定的断言要滚得动）。
    // T-running-zero：进行中但总量还没出来（后端要先列整棵树 / 做计划）；置位
    // zeroTotalArrived 后同一个任务 id 带上总量重放，模拟「总量到了」。
    let zeroTotalArrived = false
    const TASKS = () => [
      mk('T-done-empty', 'sync', 'finished', 0, 0, { note: '3 项已存在，已跳过' }),
      mk('T-done-full', 'upload', 'finished', 1000, 1000),
      mk('T-done-short', 'download', 'finished', 1000, 990),
      mk('T-failed-empty', 'upload', 'failed', 0, 0, { error: '网络错误' }),
      mk('T-failed-part', 'download', 'failed', 1000, 400, { error: '网络错误' }),
      mk('T-cancelled', 'upload', 'cancelled', 0, 0),
      mk('T-running', 'download', 'running', 1000, 250),
      mk('T-running2', 'download', 'running', 2000, 500),
      zeroTotalArrived
        ? mk('T-running-zero', 'download', 'running', 8000, 2000)
        : mk('T-running-zero', 'download', 'running', 0, 0),
      ...Array.from({ length: 16 }, (_, i) => mk(`T-extra-${i + 1}`, 'upload', 'finished', 1000, 1000)),
    ]

    page.setRequestInterception(true)
    page.on('request', (req) => {
      const url = new URL(req.url())
      try {
        if (url.pathname === '/api/transfers' && req.method() === 'GET')
          return req.respond({ status: 200, contentType: 'application/json', body: JSON.stringify(TASKS()) })
        // 取消任务的 DELETE：应答成功，让 store 把任务置为已取消（真实后端同语义）
        if (url.pathname === '/api/transfers/cancel' && req.method() === 'POST')
          return req.respond({ status: 200, contentType: 'application/json', body: JSON.stringify({ ok: true }) })
        // 事件通道给空流：不让 mock 的 SSE 事件混进来（EventSource 会照常自动重连）
        if (url.pathname === '/api/events')
          return req.respond({ status: 200, contentType: 'text/event-stream', body: '' })
      } catch {
        /* 页面已离开，响应无人接 */
      }
      return req.continue()
    })

    // 对一个作用域（传输页整个文档 / 传输坞面板）断言全部 8 种任务形状
    async function assertAll(label, scopeSel) {
      let b = await waitBlock(page, scopeSel, 'T-done-empty')
      hit(
        `${label} 已完成且无字节：没有 0%、没有字节数，保留「已完成」与备注`,
        !b.text.includes('0%') &&
          !b.text.includes('0 B') &&
          b.text.includes('已完成') &&
          b.text.includes('已跳过') &&
          b.width === null &&
          !b.indet,
        b.text
      )
      b = await waitBlock(page, scopeSel, 'T-done-full')
      hit(
        `${label} 已完成（processed = total）：100%`,
        b.text.includes('100%') && b.width === '100%',
        `${b.text} | 条宽 ${b.width}`
      )
      b = await waitBlock(page, scopeSel, 'T-done-short')
      hit(
        `${label} 已完成但字节数略少：仍按 100%`,
        b.text.includes('100%') && b.width === '100%',
        `${b.text} | 条宽 ${b.width}`
      )
      b = await waitBlock(page, scopeSel, 'T-failed-empty')
      hit(
        `${label} 失败且无字节：不画条、没有百分比，保留错误`,
        !b.text.includes('%') &&
          !b.text.includes('0 B') &&
          b.text.includes('失败') &&
          b.text.includes('网络错误') &&
          b.width === null &&
          !b.indet,
        b.text
      )
      b = await waitBlock(page, scopeSel, 'T-failed-part')
      hit(
        `${label} 失败有进度：显示实际 40%`,
        b.text.includes('40%') && b.width === '40%',
        `${b.text} | 条宽 ${b.width}`
      )
      b = await waitBlock(page, scopeSel, 'T-cancelled')
      hit(
        `${label} 已取消且无字节：没有百分比、不画条`,
        !b.text.includes('%') && b.text.includes('已取消') && b.width === null && !b.indet,
        b.text
      )
      b = await waitBlock(page, scopeSel, 'T-running')
      hit(`${label} 进行中：显示实际 25%`, b.text.includes('25%') && b.width === '25%', `${b.text} | 条宽 ${b.width}`)
      b = await waitBlock(page, scopeSel, 'T-running-zero')
      hit(
        `${label} 进行中且总量未出（total = 0）：不确定态小节在动、没有 0% 与字节、取消按钮照常`,
        b.indet &&
          /indet-move/.test(b.anim) &&
          !/(^|\D)0%/.test(b.text) &&
          !b.text.includes('0 B') &&
          b.width === null &&
          b.hasCancel,
        `${b.text} | 条宽 ${b.width} | 小节动画 ${b.anim} | 取消按钮 ${b.hasCancel}`
      )
      const whole = await page.evaluate(
        (s) => (document.querySelector(s) ?? document.body).textContent.replace(/\s+/g, ' '),
        scopeSel ?? 'body'
      )
      // 「100%」里天然含有子串「0%」，要匹配独立的 0%（第一版断言就栽在这上面）
      hit(
        `${label} 整个区域不出现独立的「0%」`,
        !/(^|\D)0%/.test(whole),
        (whole.match(/.{0,12}(^|\D)0%.{0,6}/) ?? [''])[0]
      )
    }

    try {
      await page.goto(BASE + '/', { waitUntil: 'domcontentloaded', timeout: 90000 })
      await page.waitForFunction(
        () =>
          [...document.querySelectorAll('aside button')].some(
            (b) => b.textContent.trim() === '传输' || b.title === '传输'
          ),
        { timeout: 60000 }
      )
      await page.evaluate(() =>
        [...document.querySelectorAll('aside button')]
          .find((b) => b.textContent.trim() === '传输' || b.title === '传输')
          .click()
      )
      await waitBlock(page, null, 'T-done-empty')
      await sleep(300)
      await assertAll('传输页', null)
      await page.screenshot({ path: tmpShot('transfer-view.png') })

      // 列头固定：列头是滚动区外的行，滚动区滚起来它不应位移
      const headY = () => page.$eval('[data-transfer-head]', (el) => Math.round(el.getBoundingClientRect().y))
      const headBefore = await headY()
      await page.evaluate(() => {
        document.querySelector('[data-transfer-scroll]').scrollTop = 120
      })
      await sleep(200)
      const scrolled = await page.$eval('[data-transfer-scroll]', (el) => el.scrollTop)
      const headAfter = await headY()
      hit(
        '传输页滚动：列头固定不动',
        scrolled > 0 && headBefore === headAfter,
        `scrollTop ${scrolled} | 列头 y ${headBefore} → ${headAfter}`
      )
      await page.evaluate(() => {
        document.querySelector('[data-transfer-scroll]').scrollTop = 0
      })

      // 页头（横幅第 2 行）：进行中数量胶囊
      const pillText = await page.$eval('[data-view-header-slot]', (el) => el.textContent.replace(/\s+/g, ' '))
      hit('传输页页头：进行中数量胶囊', pillText.includes('3 个进行中'), pillText)

      // 右下角胶囊条（收起态）：有确定量的行时照旧显示确定量的合计
      //（T-running + T-running2 = 750 / 3000 = 25%；总量未出的 T-running-zero 不进合计）
      {
        const p = await pillBar(page)
        hit(
          '胶囊条有确定量：确定条 25%、不是滑动小节',
          !!p && p.hasTrack && !p.indet && p.width === '25%' && !/indet-move/.test(p.anim),
          p ? `${p.text} | 条宽 ${p.width} | 小节 ${p.indet} | 动画 ${p.anim}` : '找不到胶囊条'
        )
      }

      // 展开传输坞：胶囊条在右下角（取匹配「N 个任务 / 传输」的按钮里最靠下的那个），
      // 展开后给面板打上 #dock-panel 标，断言只在这个作用域里做
      await page.evaluate(() => {
        const pill = [...document.querySelectorAll('button')]
          .filter((b) => /个任务|^传输$/.test(b.textContent.trim()))
          .sort((a, b) => b.getBoundingClientRect().y - a.getBoundingClientRect().y)[0]
        pill.click()
      })
      await page.evaluate(() => {
        const pill = [...document.querySelectorAll('button')]
          .filter((b) => /个任务|^传输$/.test(b.textContent.trim()))
          .sort((a, b) => b.getBoundingClientRect().y - a.getBoundingClientRect().y)[0]
        pill.parentElement.firstElementChild.id = 'dock-panel'
      })
      await waitBlock(page, '#dock-panel', 'T-done-empty')
      await sleep(400)
      await assertAll('传输坞', '#dock-panel')
      await page.screenshot({ path: tmpShot('transfer-dock.png') })

      // 总量到位：置位后点横幅导航列的「刷新」（重新拉一遍 GET /api/transfers，同一任务 id
      // 就地更新），T-running-zero 恢复确定态——25%、字节出现、滑动小节消失；胶囊照旧确定条
      zeroTotalArrived = true
      await page.evaluate(() => {
        document.querySelector('[data-header-row] button[title="刷新"]').click()
      })
      {
        const end = Date.now() + 10000
        let recovered = null
        while (Date.now() < end) {
          recovered = await block(page, null, 'T-running-zero')
          if (recovered && !recovered.indet && recovered.width === '25%') break
          await sleep(50)
        }
        hit(
          '总量到位后恢复确定态：25% 与字节出现、不再是滑动小节',
          !!recovered &&
            !recovered.indet &&
            recovered.width === '25%' &&
            recovered.text.includes('25%') &&
            /\d+(\.\d+)? KB \/ \d+(\.\d+)? KB/.test(recovered.text) &&
            recovered.hasCancel,
          recovered ? `${recovered.text} | 条宽 ${recovered.width} | 小节 ${recovered.indet}` : '超时未变化'
        )
        const p = await pillBar(page)
        hit(
          '胶囊条总量到位后照旧：确定条、不是滑动小节',
          !!p && p.hasTrack && !p.indet && !!p.width && !/indet-move/.test(p.anim),
          p ? `${p.text} | 条宽 ${p.width} | 小节 ${p.indet}` : '找不到胶囊条'
        )
      }

      // 取消 T-running-zero（刚从不确定态恢复的那行）：取消按钮照常可用，
      // 终态且 total 有值按已传/总量收尾、不再有滑动小节
      await page.evaluate(() => {
        const span = [...document.querySelectorAll('span[title]')].find((s) => s.title === 'T-running-zero')
        span.closest('.tf-row').querySelector('button[title="取消"]').click()
      })
      {
        const end = Date.now() + 5000
        let row = null
        while (Date.now() < end) {
          row = await block(page, null, 'T-running-zero')
          if (row && row.text.includes('已取消') && !row.hasCancel && !row.indet) break
          await sleep(50)
        }
        hit(
          '取消总量未出过的行：变「已取消」、按钮消失、没有滑动小节',
          !!row && row.text.includes('已取消') && !row.hasCancel && !row.indet,
          row ? row.text : '超时未变化'
        )
      }

      // 收起传输坞：面板卸载，后续点击只作用于传输页的行
      await page.evaluate(() => {
        const pill = [...document.querySelectorAll('button')]
          .filter((b) => /个任务|^传输$/.test(b.textContent.trim()))
          .sort((a, b) => b.getBoundingClientRect().y - a.getBoundingClientRect().y)[0]
        pill.click()
      })
      await sleep(300)

      // 取消 T-running2：行内取消按钮 → 状态变「已取消」、按钮消失
      await page.evaluate(() => {
        const span = [...document.querySelectorAll('span[title]')].find((s) => s.title === 'T-running2')
        span.closest('.tf-row').querySelector('button[title="取消"]').click()
      })
      let cancelledRow = null
      {
        const end = Date.now() + 5000
        while (Date.now() < end) {
          cancelledRow = await page.evaluate(() => {
            const span = [...document.querySelectorAll('span[title]')].find((s) => s.title === 'T-running2')
            const row = span?.closest('.tf-row')
            return row
              ? { text: row.textContent.replace(/\s+/g, ' '), hasCancel: !!row.querySelector('button[title="取消"]') }
              : null
          })
          if (cancelledRow && cancelledRow.text.includes('已取消') && !cancelledRow.hasCancel) break
          await sleep(100)
        }
      }
      hit(
        '传输页取消：进行中的行变「已取消」、按钮消失',
        !!cancelledRow && cancelledRow.text.includes('已取消') && !cancelledRow.hasCancel,
        cancelledRow ? cancelledRow.text : '超时未变化'
      )

      // 清空已完成：终态行全部清掉，进行中的 T-running 保留。
      // 按钮在横幅第 3 行的命令栏（[data-view-command-slot]），不在第 2 行页头里
      await page.evaluate(() => {
        const slot = document.querySelector('[data-view-command-slot]')
        const btn = [...(slot?.querySelectorAll('button') ?? [])].find((b) => b.textContent.trim() === '清空已完成')
        if (!btn) throw new Error('找不到命令栏按钮：清空已完成')
        btn.click()
      })
      await sleep(300)
      const afterClear = await page.evaluate(() => ({
        rows: [...document.querySelectorAll('.tf-row')].map((r) => r.querySelector('span[title]')?.title ?? ''),
        empty: document.body.textContent.includes('暂无传输任务'),
        pill: document.querySelector('[data-view-header-slot]').textContent.replace(/\s+/g, ' '),
      }))
      hit(
        '传输页清空已完成：只清终态，进行中的行保留',
        afterClear.rows.length === 1 &&
          afterClear.rows[0] === 'T-running' &&
          !afterClear.empty &&
          afterClear.pill.includes('1 个进行中'),
        `剩 ${JSON.stringify(afterClear.rows)} | 空态 ${afterClear.empty} | 页头「${afterClear.pill}」`
      )
      await page.screenshot({ path: tmpShot('transfer-cleared.png') })
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('transfer-error.png') }).catch(() => {})
    }
  })

  // 第二个隐身上下文：进行中的行只有不确定态（总量都没出来）——胶囊条画滑动小节；
  // 取消其一后仍剩不确定态的行，胶囊照旧滑动小节。
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 900, deviceScaleFactor: 1 })
    wireErrors(page, '传输坞合计', hit, errors)
    const TASKS2 = [
      mk('Z-a', 'download', 'running', 0, 0),
      mk('Z-b', 'download', 'running', 0, 0),
      mk('Z-done', 'sync', 'finished', 0, 0, { note: '整次没有内容要传' }),
    ]
    page.setRequestInterception(true)
    page.on('request', (req) => {
      const url = new URL(req.url())
      try {
        if (url.pathname === '/api/transfers' && req.method() === 'GET')
          return req.respond({ status: 200, contentType: 'application/json', body: JSON.stringify(TASKS2) })
        if (url.pathname === '/api/transfers/cancel' && req.method() === 'POST')
          return req.respond({ status: 200, contentType: 'application/json', body: JSON.stringify({ ok: true }) })
        if (url.pathname === '/api/events')
          return req.respond({ status: 200, contentType: 'text/event-stream', body: '' })
      } catch {
        /* 页面已离开，响应无人接 */
      }
      return req.continue()
    })

    try {
      await page.goto(BASE + '/', { waitUntil: 'domcontentloaded', timeout: 90000 })
      await page.waitForFunction(
        () =>
          [...document.querySelectorAll('aside button')].some(
            (b) => b.textContent.trim() === '传输' || b.title === '传输'
          ),
        { timeout: 60000 }
      )
      await page.evaluate(() =>
        [...document.querySelectorAll('aside button')]
          .find((b) => b.textContent.trim() === '传输' || b.title === '传输')
          .click()
      )
      const zb = await waitBlock(page, null, 'Z-a')
      hit(
        '传输页只有不确定态的行：行内滑动小节、没有 0% 与字节、取消按钮照常',
        zb.indet && /indet-move/.test(zb.anim) && !/(^|\D)0%/.test(zb.text) && !zb.text.includes('0 B') && zb.hasCancel,
        `${zb.text} | 条宽 ${zb.width} | 小节动画 ${zb.anim}`
      )
      // 胶囊条（收起态）：没有任何确定量 → 滑动小节、无内联宽度
      await page.waitForFunction(
        () => [...document.querySelectorAll('button')].some((b) => /个任务/.test(b.textContent.trim())),
        {
          timeout: 10000,
        }
      )
      {
        const p = await pillBar(page)
        hit(
          '胶囊条只有不确定态的行：滑动小节在动、没有确定条',
          !!p && p.hasTrack && p.indet && /indet-move/.test(p.anim) && !p.width && p.text.includes('2 个任务'),
          p ? `${p.text} | 条宽 ${p.width} | 小节 ${p.indet} | 动画 ${p.anim}` : '找不到胶囊条'
        )
      }
      await page.screenshot({ path: tmpShot('transfer-pill-indet.png') })

      // 取消 Z-a：行变「已取消」且不画条；仍剩一条不确定态的行 → 胶囊照旧滑动小节
      await page.evaluate(() => {
        const span = [...document.querySelectorAll('span[title]')].find((s) => s.title === 'Z-a')
        span.closest('.tf-row').querySelector('button[title="取消"]').click()
      })
      {
        const end = Date.now() + 5000
        let row = null
        while (Date.now() < end) {
          row = await block(page, null, 'Z-a')
          if (row && row.text.includes('已取消') && !row.hasCancel && !row.indet) break
          await sleep(50)
        }
        hit(
          '取消不确定态的行（total = 0）：变「已取消」、不画条也没有滑动小节',
          !!row && row.text.includes('已取消') && !row.hasCancel && !row.indet && row.width === null,
          row ? row.text : '超时未变化'
        )
        const p = await pillBar(page)
        hit(
          '取消后仍剩不确定态的行：胶囊条照旧滑动小节',
          !!p && p.hasTrack && p.indet && /indet-move/.test(p.anim) && !p.width,
          p ? `${p.text} | 条宽 ${p.width} | 小节 ${p.indet}` : '找不到胶囊条'
        )
      }
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('transfer-pill-error.png') }).catch(() => {})
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第四节：叠放弹窗的 Esc ----------
// 曾经的 bug：同步任务编辑器上叠开「选择云端文件夹」后按 Esc，两层一起关。
// 现在的约定：Esc 只关最上面一层，再按一次才关下一层（判定在 GlassModal 的弹窗栈）。
// 界面上真实存在的两层组合：同步任务编辑器（视图级弹窗）+ 选择器（dialogs store 的
// 弹窗），以及设置页的账号对话框 + 选择器（dialogs 栈里叠的两层 store 弹窗，
// 见第七节）。
async function escStackSection(browser, check, errors) {
  console.log('—— 回归：叠放弹窗的 Esc ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, 'Esc叠放', hit, errors)
    installFakeTree(page) // 选择器要加载目录列表，假树应答

    // 两层弹窗的可见性：编辑器 h2 = 新建同步任务，选择器 h2 = 选择云端文件夹
    const snap = () =>
      page.evaluate(() => ({
        editor: [...document.querySelectorAll('h2')].some((h) => h.textContent.trim() === '新建同步任务'),
        picker: [...document.querySelectorAll('h2')].some((h) => h.textContent.trim() === '选择云端文件夹'),
      }))

    async function clickButton(text, root = 'button') {
      const handle = await page.evaluateHandle(
        (t, r) => [...document.querySelectorAll(r)].find((b) => b.textContent.trim() === t || b.title === t) ?? null,
        text,
        root
      )
      const el = handle.asElement()
      if (!el) throw new Error(`找不到按钮：${text}`)
      await el.click()
    }

    // 进同步页 → 新建任务 → 点云盘输入框旁的按钮叠开选择器
    async function openEditor() {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await clickButton('同步', 'aside button')
      await clickButton('新建同步任务')
      return waitFor(snap, (s) => s.editor && !s.picker, '编辑器打开')
    }
    const openPicker = () =>
      page
        .evaluate(() => {
          const input = document.querySelector('input[placeholder="/备份"]')
          input.parentElement.querySelector('button').click()
        })
        .then(() => waitFor(snap, (s) => s.editor && s.picker, '选择器叠开'))

    try {
      let s = await openEditor()
      s = await openPicker()
      hit('E1 编辑器上叠开选择器：两层同时可见', s.editor && s.picker, JSON.stringify(s))
      await page.screenshot({ path: tmpShot('esc-stack-two.png') })

      await page.keyboard.press('Escape')
      s = await waitFor(snap, (s) => !s.picker, '第一层 Esc 生效')
      hit('E2 Esc 只关最上面一层：选择器关了、编辑器还在', !s.picker && s.editor, JSON.stringify(s))
      await page.screenshot({ path: tmpShot('esc-stack-one.png') })

      await page.keyboard.press('Escape')
      s = await waitFor(snap, (s) => !s.editor, '第二层 Esc 生效')
      hit('E3 再按 Esc：编辑器才关', !s.picker && !s.editor, JSON.stringify(s))

      // 再开关一遍：确认出栈没有残留（残留会让单层弹窗的 Esc 失灵或一次连关多层）
      s = await openEditor()
      s = await openPicker()
      hit('E4 重开后两层照常叠放', s.editor && s.picker, JSON.stringify(s))
      await page.keyboard.press('Escape')
      s = await waitFor(snap, (s) => !s.picker && s.editor, '重开后第一层 Esc')
      hit('E5 重开后 Esc 仍只关选择器', s.editor && !s.picker, JSON.stringify(s))
      await page.keyboard.press('Escape')
      s = await waitFor(snap, (s) => !s.editor, '重开后第二层 Esc')
      hit('E6 重开后逐层关到全闭：栈无残留', !s.editor && !s.picker, JSON.stringify(s))

      // E7–E9：弹窗开着时底下窗格快捷键不动作。双击文件行打开预览后焦点仍留在行上，
      // 曾经的既有行为：Esc 关预览的同时清空选区，Delete 在预览盖着时照常弹删除确认。
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      // E1–E6 顶替过同步页，会话恢复会落回同步页（标签顶替语义）：点「个人云」顶替回文件页
      await page.waitForFunction(() => !!document.querySelector('aside nav button[title="个人云"]'), { timeout: 30000 })
      await page.evaluate(() => {
        document.querySelector('aside nav button[title="个人云"]')?.click()
      })
      await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, {
        timeout: 30000,
      })
      const deletePosts = [] // POST /api/files/delete 记录，E8 断言零请求
      page.on('request', (req) => {
        try {
          if (new URL(req.url()).pathname === '/api/files/delete' && req.method() === 'POST') deletePosts.push(1)
        } catch {
          /* 页面已离开 */
        }
      })
      // 真实双击（原因见 dblClickAt 注释）：第一次按下置选区，dblclick 打开预览。
      // 先双击进「文档」再点面包屑回根：导航会触发 focusRoot 把键盘焦点落到窗格根
      // （点击行不改变焦点），这样按 Delete / Esc 的 keydown 才会到达根元素——
      // 否则焦点停在 body 上，守卫与否都不会触发，E8/E9 会假绿。
      const drow = await page.$('[data-file-item="文档"]')
      if (!drow) throw new Error('找不到行：文档')
      const dc = await center(drow)
      await dblClickAt(page, dc.x, dc.y)
      await page.waitForFunction(
        () => [...document.querySelectorAll('.no-scrollbar button')].some((b) => b.textContent.trim() === '根目录'),
        { timeout: 15000 }
      )
      await page.evaluate(() => {
        const bar = [...document.querySelectorAll('.no-scrollbar')].find((el) =>
          [...el.querySelectorAll('button')].some((b) => b.textContent.trim() === '根目录')
        )
        ;[...bar.querySelectorAll('button')].find((b) => b.textContent.trim() === '根目录').click()
      })
      await page.waitForFunction(() => document.querySelector('[data-file-item="a.txt"]'), { timeout: 15000 })
      const prow = await page.$('[data-file-item="a.txt"]')
      if (!prow) throw new Error('找不到行：a.txt')
      const pc = await center(prow)
      await dblClickAt(page, pc.x, pc.y)
      // 预览弹窗（h2 = 文件名）、删除确认框（h2 含「删除」）、当前选中的行、焦点位置
      const fsSnap = () =>
        page.evaluate(() => ({
          preview: [...document.querySelectorAll('h2')].some((h) => h.textContent.trim() === 'a.txt'),
          confirm: [...document.querySelectorAll('h2')].some((h) => h.textContent.includes('删除')),
          selected: [...document.querySelectorAll('[data-file-item].selected')].map((el) =>
            el.getAttribute('data-file-item')
          ),
          focusInPane: document.activeElement?.hasAttribute('data-pane-root') === true,
        }))
      const f7 = await waitFor(fsSnap, (f) => f.preview, '预览打开')
      hit(
        'E7 双击文件行打开预览：预览开着、焦点在窗格根、选区仍是该文件',
        f7.focusInPane && f7.selected.join() === 'a.txt',
        JSON.stringify(f7)
      )
      await page.screenshot({ path: tmpShot('esc-stack-preview.png') })

      await page.keyboard.press('Delete')
      await sleep(400)
      const f8 = await fsSnap()
      hit(
        'E8 预览开着按 Delete：预览还在、不弹确认框、不发删除请求',
        f8.preview && !f8.confirm && deletePosts.length === 0,
        `${JSON.stringify(f8)} | 删除请求 ${deletePosts.length} 次`
      )

      await page.keyboard.press('Escape')
      const f9 = await waitFor(fsSnap, (f) => !f.preview, 'Esc 关闭预览')
      hit(
        'E9 Esc 只关预览：选区保持不变',
        !f9.preview && !f9.confirm && f9.selected.join() === 'a.txt',
        JSON.stringify(f9)
      )
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('esc-stack-error.png') }).catch(() => {})
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第五节：上传后自动刷新（FileView / UploadLocalDialog / transfer store） ----------
// 用户反馈：粘贴上传后当前文件夹不自动出现新文件，要手动刷新。现在的约定：
// - POST /api/upload 只代表本地服务收下文件；「上传完成」提示与目录刷新都等后台任务的
//   终态事件（实时事件里从非终态进入终态，或一上来就是终态的新任务）；
// - 浏览器上传先经 POST /api/upload/begin 登记：响应一到任务行就按后端 task_id 建好
//   （事件通道在线时的常态，没有本地行），SSE 快照随后覆盖它；
// - 事件通道离线 / 旧后端（begin 404）才退回「本地任务行 + 响应里的 task_id 并入后端
//   任务」——SSE 广播先于响应到达（竞态）也只留一行；
// - GET /api/transfers 重放的历史任务绝不触发刷新；多个任务几乎同时完成合并成一次提示与刷新；
// - 失败 / 取消也刷新一次，失败提示带原因。
// 手法：拦截 /api/files/list、/api/upload（+ /local）、/api/dialog/pick（绝不能让系统
// 选择框弹出）、/api/transfers；/api/events 不经网络——注入 EventSource 替身，测试里按时序推事件。

// 上传节用的假目录树（本节私有：断言会往里加「新上传的文件」，不能与其他节共用）
const UPLOAD_FS_BASE = {
  '/': { dirs: [], files: ['a.txt', 'b.jpg'] },
}

// 页面级环境：EventSource 替身 + toast 采集（记录每条文案出现过的最大同时条数）
const PAGE_INJECT = () => {
  class FakeEventSource {
    static all = []
    constructor(url) {
      this.url = url
      this.readyState = 0
      FakeEventSource.all.push(this)
      setTimeout(() => {
        this.readyState = 1
        if (this.onopen) this.onopen()
      }, 0)
    }
    close() {
      this.readyState = 2
    }
  }
  window.EventSource = FakeEventSource
  window.__ssePush = (obj) => {
    const data = JSON.stringify(obj)
    for (const es of FakeEventSource.all) if (es.onmessage) es.onmessage({ data })
  }
  window.__toastMax = {}
  const countToasts = () => {
    const host = document.querySelector('.z-\\[90\\]')
    if (!host) return
    const now = {}
    for (const el of host.querySelectorAll('span')) {
      const t = el.textContent.trim()
      if (t) now[t] = (now[t] ?? 0) + 1
    }
    for (const t of Object.keys(now)) {
      window.__toastMax[t] = Math.max(window.__toastMax[t] ?? 0, now[t])
    }
  }
  const mo = new MutationObserver(countToasts)
  const install = () => {
    const host = document.querySelector('.z-\\[90\\]')
    if (host) {
      mo.observe(host, { childList: true, subtree: true, characterData: true })
      countToasts()
    } else setTimeout(install, 120)
  }
  install()
}

async function uploadSection(browser, check, errors) {
  console.log('—— 回归：上传后自动刷新 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }

  // 搭一个可编排的页面：假树 / 上传接口 / 选择器 / 任务列表全部拦截，SSE 由测试推送
  async function withUploadPage(tag, run) {
    await withFreshContext(browser, async (ctx) => {
      const page = await ctx.newPage()
      await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
      wireErrors(page, tag, hit, errors)
      await page.evaluateOnNewDocument(PAGE_INJECT)

      const fs = JSON.parse(JSON.stringify(UPLOAD_FS_BASE))
      const requests = [] // { path, t }
      const conf = {
        uploadDelay: 100,
        uploadBody: { task_id: 'up-1' },
        onUpload: null, // 收到上传 POST 时回调（可往假树里加文件，模拟云端出现新文件）
        transfers: [],
      }
      page.setRequestInterception(true)
      page.on('request', (req) => {
        const url = new URL(req.url())
        const p = url.pathname
        try {
          if (p === '/api/files/list') {
            const dir = url.searchParams.get('path') ?? '/'
            requests.push({ path: dir, t: Date.now() })
            const d = fs[dir]
            return setTimeout(() => {
              try {
                if (!d)
                  return req.respond({
                    status: 404,
                    contentType: 'application/json',
                    body: JSON.stringify({ code: 'not_found', message: '文件不存在' }),
                  })
                const items = d.files.map((name) => ({
                  name,
                  kind: 'file',
                  size: 12,
                  modified: '2026-01-01T00:00:00Z',
                }))
                req.respond({
                  status: 200,
                  contentType: 'application/json',
                  body: JSON.stringify({ path: dir, total: items.length, items }),
                })
              } catch {
                /* 页面已离开，响应无人接 */
              }
            }, 80)
          }
          // 上传登记（新协议第一步）：照后端的形态回「登记成功、没有要跳过的」，任务 id 与
          // 数据请求的响应同一个——时序仍由下面的 uploadDelay / SSE 推送编排
          if (p === '/api/upload/begin' && req.method() === 'POST') {
            let files = []
            try {
              files = JSON.parse(req.postData() ?? '{}').files ?? []
            } catch {
              /* 按「没有文件」处理，由后续断言报告 */
            }
            const name = files.length === 1 ? String(files[0].name).split('/').pop() : `上传 ${files.length} 个文件`
            return req
              .respond({
                status: 200,
                contentType: 'application/json',
                body: JSON.stringify({
                  task_id: conf.uploadBody.task_id ?? null,
                  name,
                  skip: [],
                }),
              })
              .catch(() => {})
          }
          if (p === '/api/upload' && req.method() === 'POST') {
            conf.onUpload?.()
            return setTimeout(
              () =>
                req
                  .respond({
                    status: 200,
                    contentType: 'application/json',
                    body: JSON.stringify(conf.uploadBody),
                  })
                  .catch(() => {}),
              conf.uploadDelay
            )
          }
          if (p === '/api/upload/local' && req.method() === 'POST') {
            conf.onUpload?.()
            return setTimeout(
              () =>
                req
                  .respond({
                    status: 200,
                    contentType: 'application/json',
                    body: JSON.stringify({ task_id: 'loc-1' }),
                  })
                  .catch(() => {}),
              40
            )
          }
          // 绝不能让真正的系统选择框弹到用户桌面上：固定回一个假本机路径
          if (p === '/api/dialog/pick' && req.method() === 'POST')
            return req.respond({
              status: 200,
              contentType: 'application/json',
              body: JSON.stringify({ paths: ['C:\\fake\\本机新文件.txt'] }),
            })
          if (p === '/api/transfers')
            return req.respond({
              status: 200,
              contentType: 'application/json',
              body: JSON.stringify(conf.transfers),
            })
        } catch {
          /* 页面已离开 */
        }
        return req.continue()
      })

      const helpers = {
        page,
        conf,
        fs,
        requests,
        count: (path) => requests.filter((r) => r.path === path).length,
        ssePush: (evt) => page.evaluate((o) => window.__ssePush(o), evt),
        toastMax: () => page.evaluate(() => window.__toastMax),
        // 在聚焦的文件窗格上派发带文件的合成 paste 事件（粘贴上传入口）
        paste: () =>
          page.evaluate(() => {
            const root = document.querySelector('[data-pane-root]')
            root.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
            root.focus()
            const dt = new DataTransfer()
            dt.items.add(new File(['hello'], '新文件.txt', { type: 'text/plain' }))
            root.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }))
          }),
        // 展开传输坞；任务行（span[title=名字]）都挂在胶囊按钮的父容器里
        openDock: async () => {
          await page.waitForFunction(
            () => [...document.querySelectorAll('button')].some((b) => /个任务|^传输$/.test(b.textContent.trim())),
            { timeout: 10000 }
          )
          await page.evaluate(() => {
            const pill = [...document.querySelectorAll('button')]
              .filter((b) => /个任务|^传输$/.test(b.textContent.trim()))
              .sort((a, b) => b.getBoundingClientRect().y - a.getBoundingClientRect().y)[0]
            pill.click()
          })
          await sleep(120)
          await page.evaluate(() => {
            const pill = [...document.querySelectorAll('button')]
              .filter((b) => /个任务|^传输$/.test(b.textContent.trim()))
              .sort((a, b) => b.getBoundingClientRect().y - a.getBoundingClientRect().y)[0]
            const box = pill.parentElement
            const panel = box.firstElementChild
            if (panel && panel !== pill) panel.id = 'dock-panel'
          })
        },
        // 传输坞里标题为 title 的任务行：数量 + 行文本
        rows: (title) =>
          page.evaluate((t) => {
            const box = document.getElementById('dock-panel')?.parentElement
            if (!box) return { n: 0, text: '' }
            const spans = [...box.querySelectorAll('span[title]')].filter((s) => s.title === t)
            const row = spans[0]?.parentElement?.parentElement
            return { n: spans.length, text: row ? row.textContent.replace(/\s+/g, ' ').trim() : '' }
          }, title),
      }
      try {
        await run(helpers)
      } catch (e) {
        hit(`${tag}：脚本执行中断`, false, String(e).slice(0, 300))
        await page.screenshot({ path: tmpShot(`upload-${tag}.png`) }).catch(() => {})
      }
    })
  }

  // 打开页面等首屏稳定，返回 baseline（当前目录的列表请求数）
  async function openAndSettle(page) {
    await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
    await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, {
      timeout: 30000,
    })
    await sleep(300)
  }

  // U1 粘贴上传（正常序：响应先到，SSE 后到）
  await withUploadPage('U1粘贴', async (h) => {
    await openAndSettle(h.page)
    const n0 = h.count('/')
    h.conf.onUpload = () => {
      if (!h.fs['/'].files.includes('新文件.txt')) h.fs['/'].files.push('新文件.txt')
    }
    const samples = []
    const sampler = setInterval(() => {
      h.rows('新文件.txt')
        .then((r) => samples.push(r))
        .catch(() => {})
    }, 50)
    try {
      await h.paste()
      await h.openDock()
      await sleep(260) // 响应（+100ms）已到，SSE 还没推
      let r = await h.rows('新文件.txt')
      hit('U1 响应返回后任务行就位（本地行）', r.n === 1, JSON.stringify(r))
      hit('U1 云端没传完时任务行未完成', r.text.includes('进行中') && !r.text.includes('已完成'), r.text)
      let tm = await h.toastMax()
      hit(
        'U1 云端没传完时没有「上传完成」提示',
        !Object.keys(tm).some((t) => t.includes('上传完成')),
        JSON.stringify(tm)
      )
      hit('U1 云端没传完时目录没有被刷新', h.count('/') === n0, `基线 ${n0}，实际 ${h.count('/')}`)
      await h.ssePush({
        id: 'up-1',
        kind: 'upload',
        name: '新文件.txt',
        total: 100,
        processed: 50,
        confirmed: false,
        status: 'running',
        error: null,
      })
      await sleep(150)
      r = await h.rows('新文件.txt')
      hit('U1 交接后进度按后端事件走（50%）', r.n === 1 && r.text.includes('50%'), JSON.stringify(r))
      tm = await h.toastMax()
      hit('U1 running 阶段仍没有完成提示', !Object.keys(tm).some((t) => t.includes('上传完成')), JSON.stringify(tm))
      hit('U1 running 阶段目录没有被刷新', h.count('/') === n0, `基线 ${n0}，实际 ${h.count('/')}`)
      await h.ssePush({
        id: 'up-1',
        kind: 'upload',
        name: '新文件.txt',
        total: 100,
        processed: 100,
        confirmed: false,
        status: 'finished',
        error: null,
      })
      let appeared = true
      try {
        await h.page.waitForFunction(() => !!document.querySelector('[data-file-item="新文件.txt"]'), {
          timeout: 1000,
        })
      } catch {
        appeared = false
      }
      hit('U1 finished 后 1 秒内新文件出现在文件视图', appeared, 'DOM 里没有新文件')
      hit('U1 finished 后目录被重新请求', h.count('/') > n0, `基线 ${n0}，实际 ${h.count('/')}`)
      tm = await h.toastMax()
      hit(
        'U1 完成提示恰一次',
        tm['上传完成：新文件.txt'] === 1 && !Object.keys(tm).some((t) => t.includes('上传失败')),
        JSON.stringify(tm)
      )
      r = await h.rows('新文件.txt')
      hit('U1 完成后任务行仍在且只剩一行（后端 id）', r.n === 1 && r.text.includes('已完成'), JSON.stringify(r))
    } finally {
      clearInterval(sampler)
    }
    hit(
      'U1 全程任务只有一行',
      samples.length > 0 &&
        samples.findIndex((s) => s.n > 0) !== -1 &&
        samples.slice(samples.findIndex((s) => s.n > 0)).every((s) => s.n === 1),
      JSON.stringify(samples.filter((s) => s.n > 1).slice(0, 3))
    )
  })

  // U2 竞态：SSE 任务事件先到，上传响应延迟到 finished 之后才放行
  await withUploadPage('U2竞态', async (h) => {
    await openAndSettle(h.page)
    const n0 = h.count('/')
    h.conf.uploadDelay = 600
    h.conf.onUpload = () => {
      if (!h.fs['/'].files.includes('新文件.txt')) h.fs['/'].files.push('新文件.txt')
    }
    const samples = []
    const sampler = setInterval(() => {
      h.rows('新文件.txt')
        .then((r) => samples.push(r))
        .catch(() => {})
    }, 50)
    try {
      await h.paste()
      await h.openDock()
      await sleep(80)
      await h.ssePush({
        id: 'up-1',
        kind: 'upload',
        name: '新文件.txt',
        total: 100,
        processed: 20,
        confirmed: false,
        status: 'running',
        error: null,
      })
      await sleep(220) // t=300：finished，此时响应（+600ms）还没回来
      let r = await h.rows('新文件.txt')
      hit('U2 响应未到时也只剩一行（SSE 行接管）', r.n === 1, JSON.stringify(r))
      await h.ssePush({
        id: 'up-1',
        kind: 'upload',
        name: '新文件.txt',
        total: 100,
        processed: 100,
        confirmed: false,
        status: 'finished',
        error: null,
      })
      await sleep(700) // t=1000：合并窗口（+500ms）已过、响应（+600ms）已放行
      r = await h.rows('新文件.txt')
      hit('U2 响应放行后仍只有一行', r.n === 1, JSON.stringify(r))
      hit('U2 竞态下目录仍被刷新', h.count('/') > n0, `基线 ${n0}，实际 ${h.count('/')}`)
      await h.page.waitForFunction(() => !!document.querySelector('[data-file-item="新文件.txt"]'), {
        timeout: 3000,
      })
      const tm = await h.toastMax()
      hit('U2 竞态下完成提示恰一次', tm['上传完成：新文件.txt'] === 1, JSON.stringify(tm))
    } finally {
      clearInterval(sampler)
    }
    hit(
      'U2 全程任务只有一行',
      samples.length > 0 &&
        samples.findIndex((s) => s.n > 0) !== -1 &&
        samples.slice(samples.findIndex((s) => s.n > 0)).every((s) => s.n === 1),
      JSON.stringify(samples.filter((s) => s.n > 1).slice(0, 3))
    )
  })

  // U3 本机路径上传（命令栏「上传文件」→ 弹窗 → /api/upload/local）
  await withUploadPage('U3本机', async (h) => {
    await openAndSettle(h.page)
    const n0 = h.count('/')
    h.conf.onUpload = () => {
      if (!h.fs['/'].files.includes('本机新文件.txt')) h.fs['/'].files.push('本机新文件.txt')
    }
    await h.page.click('button[title="新建"]')
    await sleep(150)
    await h.page.evaluate(() => {
      const item = [...document.querySelectorAll('button.menu-item')].find((b) => b.textContent.includes('上传文件'))
      if (!item) throw new Error('找不到菜单项：上传文件')
      item.click()
    })
    // 选择器被拦截，立刻返回假路径 → 上传本机文件弹窗（卡片里显示假文件名）
    let dialogShown = true
    try {
      await h.page.waitForFunction(
        () => {
          const h2 = [...document.querySelectorAll('h2')].find((x) => x.textContent.trim() === '上传本机文件')
          const card = h2?.closest('.cirrus-glass-strong')
          return !!card && card.textContent.includes('本机新文件.txt')
        },
        { timeout: 5000 }
      )
    } catch {
      dialogShown = false
    }
    const dlg = dialogShown
      ? await h.page.evaluate(() => {
          const h2 = [...document.querySelectorAll('h2')].find((x) => x.textContent.trim() === '上传本机文件')
          return h2?.closest('.cirrus-glass-strong')?.textContent.replace(/\s+/g, ' ').trim() ?? ''
        })
      : ''
    hit('U3 选择器返回假路径，弹窗显示本机文件名', dialogShown && dlg.includes('本机新文件.txt'), dlg)
    await h.page.evaluate(() => {
      const btn = [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === '上传')
      btn.click()
    })
    await sleep(300) // POST 已返回（+40ms），任务交给后端
    let tm = await h.toastMax()
    hit(
      'U3 交接后不再弹「已提交本机上传」',
      !Object.keys(tm).some((t) => t.includes('已提交本机上传')),
      JSON.stringify(tm)
    )
    await h.ssePush({
      id: 'loc-1',
      kind: 'upload',
      name: '本机新文件.txt',
      total: 100,
      processed: 40,
      confirmed: false,
      status: 'running',
      error: null,
    })
    await h.openDock()
    await h.ssePush({
      id: 'loc-1',
      kind: 'upload',
      name: '本机新文件.txt',
      total: 100,
      processed: 100,
      confirmed: false,
      status: 'finished',
      error: null,
    })
    await h.page.waitForFunction(() => !!document.querySelector('[data-file-item="本机新文件.txt"]'), {
      timeout: 3000,
    })
    hit('U3 finished 后新文件出现在文件视图', true)
    hit('U3 finished 后目录被重新请求', h.count('/') > n0, `基线 ${n0}，实际 ${h.count('/')}`)
    const r = await h.rows('本机新文件.txt')
    hit('U3 任务只有一行（后端行）', r.n === 1 && r.text.includes('已完成'), JSON.stringify(r))
    tm = await h.toastMax()
    hit('U3 完成提示恰一次', tm['上传完成：本机新文件.txt'] === 1, JSON.stringify(tm))
  })

  // U4 失败：failed + error → 失败提示带原因、无成功提示、仍刷新一次
  await withUploadPage('U4失败', async (h) => {
    await openAndSettle(h.page)
    const n0 = h.count('/')
    await h.paste()
    await h.openDock()
    await sleep(200)
    await h.ssePush({
      id: 'up-1',
      kind: 'upload',
      name: '新文件.txt',
      total: 100,
      processed: 30,
      confirmed: false,
      status: 'running',
      error: null,
    })
    await sleep(120)
    await h.ssePush({
      id: 'up-1',
      kind: 'upload',
      name: '新文件.txt',
      total: 100,
      processed: 30,
      confirmed: false,
      status: 'failed',
      error: '云端拒绝写入',
    })
    let tm = {}
    const end = Date.now() + 2500
    while (Date.now() < end) {
      tm = await h.toastMax()
      if (Object.keys(tm).some((t) => t.includes('上传失败'))) break
      await sleep(60)
    }
    hit('U4 失败提示带原因', tm['上传失败：新文件.txt（云端拒绝写入）'] === 1, JSON.stringify(tm))
    hit('U4 失败时没有成功提示', !Object.keys(tm).some((t) => t.includes('上传完成')), JSON.stringify(tm))
    await sleep(400)
    hit('U4 失败也刷新一次目录', h.count('/') > n0, `基线 ${n0}，实际 ${h.count('/')}`)
    const r = await h.rows('新文件.txt')
    hit('U4 任务行显示失败与原因', r.n === 1 && r.text.includes('云端拒绝写入'), JSON.stringify(r))
  })

  // U5 加载不风暴：/api/transfers 重放 3 条已完成上传，绝不触发刷新
  await withUploadPage('U5风暴', async (h) => {
    const mk = (id) => ({
      id,
      kind: 'upload',
      name: id,
      target: '',
      total: 100,
      processed: 100,
      confirmed: false,
      status: 'finished',
      error: null,
      note: null,
      createdAt: Date.now(),
    })
    h.conf.transfers = [mk('H-1'), mk('H-2'), mk('H-3')]
    await openAndSettle(h.page)
    const n0 = h.count('/')
    await sleep(3000)
    hit('U5 重放历史任务 3 秒内目录请求数不变', h.count('/') === n0, `基线 ${n0}，实际 ${h.count('/')}`)
    const tm = await h.toastMax()
    hit('U5 重放历史任务不弹完成提示', !Object.keys(tm).some((t) => t.includes('上传完成')), JSON.stringify(tm))
  })

  // U6 合并：3 个任务 300ms 内先后完成 → 目录只多刷新 1 次（最多 2 次）
  await withUploadPage('U6合并', async (h) => {
    await openAndSettle(h.page)
    const n0 = h.count('/')
    const names = ['f1.txt', 'f2.txt', 'f3.txt']
    for (let i = 0; i < 3; i++) {
      await h.ssePush({
        id: `up-${i + 1}`,
        kind: 'upload',
        name: names[i],
        total: 100,
        processed: 10,
        confirmed: false,
        status: 'running',
        error: null,
      })
    }
    await h.openDock()
    const nBefore = h.count('/')
    // 300ms 内先后 finished（非本窗口发起：不弹提示，但目录要刷新且合并）
    for (let i = 0; i < 3; i++) {
      await h.ssePush({
        id: `up-${i + 1}`,
        kind: 'upload',
        name: names[i],
        total: 100,
        processed: 100,
        confirmed: false,
        status: 'finished',
        error: null,
      })
      await sleep(100)
    }
    await sleep(1200)
    const extra = h.count('/') - nBefore
    hit('U6 三个任务同时完成只多刷新 1~2 次', extra >= 1 && extra <= 2, `基线 ${nBefore}，实际多刷 ${extra} 次`)
    const tm = await h.toastMax()
    hit('U6 非本窗口发起的任务不弹提示', !Object.keys(tm).some((t) => t.includes('上传完成')), JSON.stringify(tm))
    for (const n of names) {
      const r = await h.rows(n)
      hit(`U6 ${n} 各自一行`, r.n === 1, JSON.stringify(r))
    }
  })

  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第六节：图片页与回收站页（GalleryView / RecycleView） ----------
// 两页按「外壳契约」改版：页头 Teleport 进横幅第 2 行（[data-view-header-slot]），内容卡片
// 由外壳提供（main > div.cirrus-glass），页内只剩固定的月份槽位 / 列头 + 滚动区——没有
// 自己的玻璃卡、没有吸顶条。对着 mock 的基础形态（不设 CIRRUS_MOCK_RICH）锁定改版后的
// 形态与行为：图片页 5 项（4 图 + 1 视频 /视频/演示.mp4），回收站 115 条、默认一页 100。
// 三个场景各开独立的隐身上下文：
// - 图片页基本形态：横幅页头与格子数（mock 的 /api/gallery 曾因遍历 Map 的写法一直返回
//   空，「5 个格子」这条把它锁住）、卡片几何（四周各 8px）、分段筛选、筛选跨视图保留、
//   点格子开预览；
// - 月份槽位与每月自带标题：基础数据只有一个月份、滚不动，用请求拦截把 /api/gallery 换成
//   两个月份的假数据。槽位是卡片顶部的固定行（滚动区外、无底色），滚动时切换成「当前滚到
//   最上面的那个月」，标签透明度 = 该月自带标题滚出顶缘的比例（第一个月没有标题，恒 1）；
//   滚动区里除第一个月外每月节开头自带一行静态标题（随内容滚走，绝不吸顶）；滚回顶部回
//   到第一个月；
// - 月份刻度条：同一份假数据的独立上下文。静止完全不可见，指针靠到卡片右缘 / 滚动时显示、
//   移开 / 停下后淡出；条数 = 月份数、当前月高亮；悬停出月份胶囊；点击立即跳月（该月节
//   顶缘对齐滚动区顶缘，±1px）；不遮滚动条、长刻度不进格子区域；
// - 回收站：列头是滚动区外的固定行（无底色、滚动不动、右端补齐滚动条宽度后与行逐列对
//   齐）、选择 / Ctrl+A / 空白清除、游标翻页、剩余天数胶囊分档；Delete 只验证「会弹确认
//   框」（Esc 关掉，绝不点「彻底删除」——mock 的删除虽是内存态，脚本也不做破坏性动作）；
// - 回收站的操作进度弹窗：拦截 /api/recycle* 造假数据与可控延迟（照「操作进度弹窗」一节
//   的做法），锁定还原 / 彻底删除接进度弹窗的形态与行为——按 100 个 id 切批、计数按批
//   推进、行随批消失、取消立刻关窗且不再发新批、一批失败停留显示条目数与原因、运行中
//   命令栏按钮禁用、瞬完不闪窗。
async function viewsSection(browser, check, errors) {
  console.log('—— 回归：图片页与回收站页 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }

  // 侧栏入口：aside nav 里的六个视图按钮都带 title（文字在缩起态不渲染，按 title 找）
  const goView = (page, label) =>
    page.evaluate((t) => {
      const btn = document.querySelector(`aside nav button[title="${t}"]`)
      if (!btn) throw new Error(`找不到侧栏入口：${t}`)
      btn.click()
    }, label)

  // 外壳内容卡：main 的元素孩子（App.vue 提供，页内不再自画玻璃卡）
  const CARD = 'main > div.cirrus-glass'

  // 吸顶验证用的假 /api/gallery：两个月份各 30 张（2026-12 在前，接口按修改时间倒序）。
  // modified 直接给「YYYY-MM-DD HH:MM:SS」，store 按 modified.slice(0, 7) 分组，与真实
  // 后端的格式一致。12 月的最后一张是视频：给「筛选后槽位」用例留一个非空结果
  const FAKE_GALLERY = (() => {
    const out = []
    const push = (month, i, media = 'image') => {
      const name = `${month}-${String(i + 1).padStart(2, '0')}${media === 'video' ? '.mp4' : '.jpg'}`
      out.push({
        path: `/相册/${name}`,
        parent: '/相册',
        name,
        size: 1024 * 1024,
        modified: `${month}-${String((i % 28) + 1).padStart(2, '0')} 10:00:00`,
        media,
      })
    }
    for (let i = 0; i < 30; i++) push('2026-12', i, i === 29 ? 'video' : 'image')
    for (let i = 0; i < 30; i++) push('2026-11', i)
    return out
  })()

  // —— 场景一：图片页基本形态（对着 mock） ——
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '图片页', hit, errors)

    const gsnap = () =>
      page.evaluate((cardSel) => {
        const card = document.querySelector(cardSel)
        // 页头经 Teleport 进了横幅第 2 行，不在卡片里；分段筛选在横幅第 3 行的命令栏
        const slot = document.querySelector('[data-view-header-slot]')
        const cmd = document.querySelector('[data-view-command-slot]')
        const h2 = slot?.querySelector('h2')
        const segs = [...(cmd?.querySelectorAll('.gallery-seg-item') ?? [])]
        const aside = document.querySelector('aside')
        const bar = slot?.closest('.cirrus-glass')
        let geo = null
        if (card && aside && bar) {
          const c = card.getBoundingClientRect()
          geo = {
            left: c.left - aside.getBoundingClientRect().right,
            top: c.top - bar.getBoundingClientRect().bottom,
            right: window.innerWidth - c.right,
            bottom: window.innerHeight - c.bottom,
          }
        }
        return {
          headerTop: h2?.getBoundingClientRect().top ?? null,
          cardTop: card?.getBoundingClientRect().top ?? null,
          title: h2?.textContent.trim() ?? null,
          pills: [...(slot?.querySelectorAll('span') ?? [])]
            .map((s) => s.textContent.replace(/\s+/g, ' ').trim())
            .filter(Boolean),
          activeSeg: segs.find((s) => s.classList.contains('active'))?.textContent.trim() ?? null,
          // 只数 .gallery-month 里的格子：骨架屏的占位格子不在月份节里
          cells: card?.querySelectorAll('.gallery-month .gallery-cell').length ?? 0,
          badges: card?.querySelectorAll('.gallery-month .gallery-badge').length ?? 0,
          geo,
        }
      }, CARD)

    try {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await goView(page, '图片')
      await page.waitForFunction(
        (cardSel) => document.querySelectorAll(`${cardSel} .gallery-month .gallery-cell`).length > 0,
        { timeout: 20000 },
        CARD
      )
      let s = await gsnap()
      hit('V1 页头标题「图片」', s.title === '图片', s.title)
      hit(
        'V1 页头在横幅里（位于内容卡片上方）',
        s.headerTop != null && s.cardTop != null && s.headerTop < s.cardTop,
        `${s.headerTop} vs ${s.cardTop}`
      )
      hit('V1 数量胶囊「5 项」（mock /api/gallery 不再返回空）', s.pills.includes('5 项'), JSON.stringify(s.pills))
      hit('V2 格子数 = 5（4 图 + 1 视频）', s.cells === 5, `实际 ${s.cells}`)
      await page.screenshot({ path: tmpShot('views-gallery.png') })

      // 卡片几何：四周各离侧栏 / 标题条 / 窗口边 8px（视图根 p-2 pt-0 + main 的 pt-2）
      hit('V3 卡片左缘 = 侧栏右缘 + 8', s.geo != null && Math.abs(s.geo.left - 8) <= 1, JSON.stringify(s.geo))
      hit('V3 卡片上缘 = 标题条下缘 + 8', s.geo != null && Math.abs(s.geo.top - 8) <= 1, JSON.stringify(s.geo))
      hit('V3 卡片右缘距视口右缘 8', s.geo != null && Math.abs(s.geo.right - 8) <= 1, JSON.stringify(s.geo))
      hit('V3 卡片下缘距视口下缘 8', s.geo != null && Math.abs(s.geo.bottom - 8) <= 1, JSON.stringify(s.geo))

      // 分段筛选（状态在 store 里，切换是纯前端过滤，不发请求）
      await page.evaluate(() => {
        const btn = [...document.querySelectorAll('.gallery-seg-item')].find((b) => b.textContent.trim() === '视频')
        if (!btn) throw new Error('找不到分段筛选：视频')
        btn.click()
      })
      s = await waitFor(gsnap, (x) => x.cells === 1, '筛选「视频」生效')
      hit('V4 分段筛选「视频」：只剩 1 个格子', s.cells === 1, `实际 ${s.cells}`)
      hit('V4 视频格子带角标', s.badges === 1, `实际 ${s.badges}`)
      hit('V4 数量胶囊变「1 项」', s.pills.includes('1 项'), JSON.stringify(s.pills))

      await page.evaluate(() => {
        const btn = [...document.querySelectorAll('.gallery-seg-item')].find((b) => b.textContent.trim() === '图片')
        if (!btn) throw new Error('找不到分段筛选：图片')
        btn.click()
      })
      s = await waitFor(gsnap, (x) => x.cells === 4, '筛选「图片」生效')
      hit('V5 分段筛选「图片」：4 个格子', s.cells === 4, `实际 ${s.cells}`)
      hit('V5 数量胶囊变「4 项」', s.pills.includes('4 项'), JSON.stringify(s.pills))
      hit('V5 「图片」段处于激活态', s.activeSeg === '图片', s.activeSeg)

      // 切到 files 视图再切回：筛选保留在 store 里（会话内）
      await goView(page, '个人云')
      await goView(page, '图片')
      s = await waitFor(gsnap, (x) => x.cells > 0, '切回图片视图渲染完成')
      hit(
        'V6 切走再切回：筛选仍是「图片」（4 格）',
        s.activeSeg === '图片' && s.cells === 4,
        `${s.activeSeg} | ${s.cells} 格`
      )

      // 预览：点格子打开（GlassModal 传送到 body 的 fixed inset-0 覆盖层），Esc 关闭
      await page.evaluate(() => document.querySelector('.gallery-month .gallery-cell[title="风景.jpg"]')?.click())
      // waitForFunction 超时会抛错：转成布尔值再交给 hit，失败时报的是这条用例自己的名字
      const previewOpened = await page
        .waitForFunction(() => !!document.querySelector('body > div.fixed.inset-0'), { timeout: 5000 })
        .then(
          () => true,
          () => false
        )
      hit('V7 点格子打开预览', previewOpened)
      await page.screenshot({ path: tmpShot('views-gallery-preview.png') })
      await page.keyboard.press('Escape')
      const previewClosed = await page
        .waitForFunction(() => !document.querySelector('body > div.fixed.inset-0'), { timeout: 5000 })
        .then(
          () => true,
          () => false
        )
      hit('V7 Esc 关闭预览', previewClosed)
      // 基础数据只有一个月份：月份刻度条不渲染
      hit(
        'V7 只有一个月份时没有月份刻度条（[data-gallery-rail] 不存在）',
        await page.evaluate(() => document.querySelector('[data-gallery-rail]') === null)
      )
    } catch (e) {
      hit('图片页：脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('views-gallery-error.png') }).catch(() => {})
    }
  })

  // —— 场景二：月份槽位与每月自带标题（拦截 /api/gallery 造两个月份的数据） ——
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '图片页槽位', hit, errors)
    page.setRequestInterception(true)
    page.on('request', (req) => {
      const url = new URL(req.url())
      try {
        if (url.pathname === '/api/gallery')
          return req.respond({
            status: 200,
            contentType: 'application/json',
            body: JSON.stringify({ items: FAKE_GALLERY, dirs: 8, truncated: false }),
          })
      } catch {
        /* 页面已离开，响应无人接 */
      }
      return req.continue()
    })

    // 槽位状态：显示的月份、几何与底色；每月节的自带标题；标签透明度与行内垂直居中
    const ssnap = () =>
      page.evaluate((cardSel) => {
        const card = document.querySelector(cardSel)
        const cont = card?.querySelector('.overflow-y-auto')
        const slot = card?.querySelector('.gallery-month-slot')
        const secs = [...(card?.querySelectorAll('.gallery-month') ?? [])]
        const line = slot?.querySelector('.gallery-month-line')
        const lineRect = line?.getBoundingClientRect()
        const slotRect = slot?.getBoundingClientRect()
        const spans = [...(line?.querySelectorAll('span') ?? [])].map((x) => x.getBoundingClientRect())
        const spanUnion = spans.length
          ? { top: Math.min(...spans.map((r) => r.top)), bottom: Math.max(...spans.map((r) => r.bottom)) }
          : null
        const head = secs[1]?.querySelector('[data-gallery-month-head]')
        // 左对齐：自带标题文字、槽位文字、网格三者同一列（滚动区的 px-5 负责缩进，标题自己不再加内边距）
        const headSpan = head?.querySelector('span')?.getBoundingClientRect() ?? null
        const gridRect = secs[1]?.querySelector('.gallery-grid')?.getBoundingClientRect() ?? null
        return {
          alignX:
            headSpan && gridRect && spans.length
              ? { head: headSpan.left, slot: spans[0].left, grid: gridRect.left }
              : null,
          months: secs.map((s) => ({
            key: s.getAttribute('data-gallery-month'),
            headKey: s.querySelector('[data-gallery-month-head]')?.getAttribute('data-gallery-month-head') ?? null,
            headIsFirst: s.firstElementChild?.hasAttribute('data-gallery-month-head') ?? false,
          })),
          headText: head?.textContent.replace(/\s+/g, ' ').trim() ?? null,
          headPos: head ? getComputedStyle(head).position : null,
          headBg: head ? getComputedStyle(head).backgroundColor : null,
          cells: card?.querySelectorAll('.gallery-month .gallery-cell').length ?? 0,
          label: slot && !slot.classList.contains('is-skeleton') ? slot.textContent.replace(/\s+/g, ' ').trim() : null,
          opacity: line ? Number(getComputedStyle(line).opacity) : null,
          gap:
            slotRect && lineRect
              ? {
                  lineTop: lineRect.top - slotRect.top,
                  lineBottom: slotRect.bottom - lineRect.bottom,
                  spanTop: spanUnion ? spanUnion.top - slotRect.top : null,
                  spanBottom: spanUnion ? slotRect.bottom - spanUnion.bottom : null,
                }
              : null,
          top: slotRect?.top ?? null,
          height: slotRect?.height ?? null,
          bg: slot ? getComputedStyle(slot).backgroundColor : null,
          inScroller: slot ? !!slot.closest('.overflow-y-auto') : null,
          scrollTop: cont?.scrollTop ?? 0,
        }
      }, CARD)

    // 第二个月份节顶缘在滚动内容里的坐标（精确 scrollTo 用）：此刻上方月份节仍在渲染、
    // content-visibility 不会动布局，几何可用
    const secTopAt = () =>
      page.evaluate((cardSel) => {
        const cont = document.querySelector(`${cardSel} .overflow-y-auto`)
        const sec = document.querySelectorAll(`${cardSel} .gallery-month`)[1]
        if (!cont || !sec) return null
        return { at: sec.getBoundingClientRect().top - cont.getBoundingClientRect().top + cont.scrollTop }
      }, CARD)

    const scrollTo = (y) =>
      page.evaluate(({ cardSel, y }) => document.querySelector(`${cardSel} .overflow-y-auto`)?.scrollTo(0, y), {
        cardSel: CARD,
        y,
      })

    try {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await goView(page, '图片')
      await page.waitForFunction(
        (cardSel) => document.querySelectorAll(`${cardSel} .gallery-month .gallery-cell`).length > 0,
        { timeout: 20000 },
        CARD
      )
      await sleep(200)
      let s = await ssnap()
      hit(
        'V8 两个月份数据生效：2 个分节、60 个格子',
        s.months.length === 2 && s.cells === 60,
        `${s.months.length} 节 ${s.cells} 格`
      )
      hit(
        'V8 第一个月节没有自带标题、第二个月节开头有（key=2026-11）',
        s.months[0]?.headKey === null && s.months[1]?.headKey === '2026-11' && s.months[1]?.headIsFirst === true,
        JSON.stringify(s.months)
      )
      hit(
        'V8 自带标题文案含月份与项数（11 月 / 30 项）',
        s.headText != null && s.headText.includes('11 月') && s.headText.includes('30 项'),
        s.headText
      )
      hit(
        'V8 自带标题文字与网格左缘、槽位文字左对齐（差 ≤ 1px）',
        s.alignX != null &&
          Math.abs(s.alignX.head - s.alignX.grid) <= 1 &&
          Math.abs(s.alignX.head - s.alignX.slot) <= 1,
        JSON.stringify(s.alignX)
      )
      hit(
        'V8 自带标题是随内容滚走的静态行：position=static、无底色',
        s.headPos === 'static' && s.headBg === 'rgba(0, 0, 0, 0)',
        `position=${s.headPos} bg=${s.headBg}`
      )
      hit(
        'V8 初始槽位显示第一个月（2026 12 月 30 项）',
        s.label != null && s.label.includes('12 月') && s.label.includes('30 项'),
        s.label
      )
      hit(
        'V8 槽位是滚动区外的固定行：高 40、无底色',
        s.inScroller === false && s.height != null && Math.abs(s.height - 40) <= 1 && s.bg === 'rgba(0, 0, 0, 0)',
        JSON.stringify({ inScroller: s.inScroller, height: s.height, bg: s.bg })
      )
      hit(
        'V8 槽位文字在 40px 行内垂直居中（内层行与文字 span 的上下留白差都 ≤ 2px）',
        s.gap != null &&
          s.gap.spanTop != null &&
          Math.abs(s.gap.lineTop - s.gap.lineBottom) <= 2 &&
          Math.abs(s.gap.spanTop - s.gap.spanBottom) <= 2,
        JSON.stringify(s.gap)
      )
      const topBefore = s.top
      await page.screenshot({ path: tmpShot('views-gallery-months.png') })

      // 精确滚动：第二个月的标题完全滚出顶缘（节顶缘 + 标题行高）→ 槽位切到 11 月、标签全显
      let g = await secTopAt()
      await scrollTo(g.at + 42)
      await sleep(200)
      s = await ssnap()
      hit(
        'V9 标题完全滚出顶缘：槽位显示 11 月且标签透明度 1',
        s.scrollTop > 0 && s.label != null && s.label.includes('11 月') && s.opacity === 1,
        `scrollTop=${s.scrollTop} label=${s.label} opacity=${s.opacity}`
      )
      hit(
        'V9 滚动时槽位纹丝不动（固定行不随内容滚）',
        s.top != null && topBefore != null && Math.abs(s.top - topBefore) <= 1,
        `before=${topBefore} after=${s.top}`
      )
      await page.screenshot({ path: tmpShot('views-gallery-fade-in.png') })

      // 标题滚出一半：标签透明度约 0.5（槽位与自带标题此消彼长，同一个月不会同屏都清楚）
      g = await secTopAt()
      await scrollTo(g.at + 20)
      await sleep(200)
      s = await ssnap()
      hit(
        'V9 标题滚出一半：槽位标签透明度 ≈ 0.5（±0.15）',
        s.label != null && s.label.includes('11 月') && s.opacity != null && Math.abs(s.opacity - 0.5) <= 0.15,
        `label=${s.label} opacity=${s.opacity} scrollTop=${s.scrollTop}`
      )

      // 标题还完整在视口里（节顶缘没过滚动区顶缘）：槽位仍显示上一个月
      g = await secTopAt()
      await scrollTo(g.at - 80)
      await sleep(200)
      s = await ssnap()
      hit(
        'V9 自带标题还在视口里时槽位仍显示上一个月（12 月）',
        s.label != null && s.label.includes('12 月') && !s.label.includes('11 月'),
        `label=${s.label} scrollTop=${s.scrollTop}`
      )
      await page.screenshot({ path: tmpShot('views-gallery-head-visible.png') })

      // 滚到最后：content-visibility 的估算高度会让一次滚动不准，循环逼近到底
      for (let i = 0; i < 40; i++) {
        const atBottom = await page.evaluate((cardSel) => {
          const cont = document.querySelector(`${cardSel} .overflow-y-auto`)
          if (!cont) return true
          cont.scrollTop = cont.scrollHeight
          return cont.scrollTop + cont.clientHeight >= cont.scrollHeight - 2
        }, CARD)
        if (atBottom) break
        await sleep(60)
      }
      await sleep(200)
      s = await ssnap()
      hit(
        'V9 滚到底后槽位切到最后一个月（2026 11 月 30 项）',
        s.scrollTop > 0 && s.label != null && s.label.includes('11 月') && s.label.includes('30 项'),
        `scrollTop=${s.scrollTop} label=${s.label}`
      )
      await page.screenshot({ path: tmpShot('views-gallery-sticky.png') })

      // 滚回顶部：槽位回到第一个月
      await page.evaluate((cardSel) => {
        const cont = document.querySelector(`${cardSel} .overflow-y-auto`)
        if (cont) cont.scrollTop = 0
      }, CARD)
      await sleep(200)
      s = await ssnap()
      hit(
        'V9 滚回顶部槽位回到第一个月（12 月）',
        s.scrollTop === 0 && s.label != null && s.label.includes('12 月'),
        `scrollTop=${s.scrollTop} label=${s.label}`
      )

      // 筛选后槽位跟着当前列表走（筛选结果只剩 12 月的一部分时，槽位仍是所在月份）
      await page.evaluate(() => {
        const btn = [...document.querySelectorAll('.gallery-seg-item')].find((b) => b.textContent.trim() === '视频')
        if (!btn) throw new Error('找不到分段筛选：视频')
        btn.click()
      })
      await sleep(200)
      s = await ssnap()
      hit(
        'V9 筛选后槽位仍是所在月份（不显示错误月份）',
        s.label != null && s.label.includes('12 月') && s.cells === 1,
        `label=${s.label} cells=${s.cells}`
      )
    } catch (e) {
      hit('图片页槽位：脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('views-sticky-error.png') }).catch(() => {})
    }
  })

  // —— 场景二B：月份刻度条（同一份假 /api/gallery：两个月份） ——
  // 刻度条是滚动区右缘的覆盖层：静止完全不可见（hidden、不可交互），指针靠到卡片右缘
  // （≤ 24px、滚动区上下范围内）或正在滚动时淡入，移开 / 停下后淡出；显隐只改透明度，
  // 绝不引起布局变化。一个月一条、等距（不按内容高度）、当前月主题色长刻度；悬停出月份
  // 胶囊；点击立即跳月（该月节顶缘对齐滚动区顶缘）。右端锚在滚动条左侧 2px（实测宽度），
  // 不遮滚动条、长刻度不进格子区域。
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '图片页刻度', hit, errors)
    page.setRequestInterception(true)
    page.on('request', (req) => {
      const url = new URL(req.url())
      try {
        if (url.pathname === '/api/gallery')
          return req.respond({
            status: 200,
            contentType: 'application/json',
            body: JSON.stringify({ items: FAKE_GALLERY, dirs: 8, truncated: false }),
          })
      } catch {
        /* 页面已离开，响应无人接 */
      }
      return req.continue()
    })

    // 刻度条状态：逻辑态、滚动条宽度、根与各条的右缘、当前月长刻度、悬停胶囊
    const rsnap = () =>
      page.evaluate((cardSel) => {
        const card = document.querySelector(cardSel)
        const cont = card?.querySelector('.overflow-y-auto')
        const rail = document.querySelector('[data-gallery-rail]')
        const ticks = [...(rail?.querySelectorAll('[data-gallery-rail-tick]') ?? [])]
        const r = (el) => {
          if (!el) return null
          const b = el.getBoundingClientRect()
          return { left: b.left, right: b.right, top: b.top, bottom: b.bottom }
        }
        const grid = card?.querySelector('.gallery-month .gallery-grid')
        return {
          state: rail?.getAttribute('data-state') ?? null,
          canClick: rail?.classList.contains('can-click') ?? false,
          sb: cont ? cont.offsetWidth - cont.clientWidth : null,
          scroller: r(cont),
          railRect: r(rail),
          gridRight: grid?.getBoundingClientRect().right ?? null,
          currentLine: r(document.querySelector('[data-gallery-rail-tick][data-current="1"] .gallery-rail-line')),
          ticks: ticks.map((t) => {
            const b = t.getBoundingClientRect()
            return {
              key: t.getAttribute('data-gallery-rail-tick'),
              current: t.getAttribute('data-current') === '1',
              right: b.right,
            }
          }),
          label: document.querySelector('[data-gallery-rail-label]')?.textContent.replace(/\s+/g, ' ').trim() ?? null,
          scrollTop: cont?.scrollTop ?? 0,
        }
      }, CARD)

    // 槽位文字与标签透明度（跳转后自带标题在顶、槽位标签应为 0）
    const slotSnap = () =>
      page.evaluate((cardSel) => {
        const slot = document.querySelector(`${cardSel} .gallery-month-slot`)
        const line = slot?.querySelector('.gallery-month-line')
        return {
          label: slot ? slot.textContent.replace(/\s+/g, ' ').trim() : null,
          opacity: line ? Number(getComputedStyle(line).opacity) : null,
        }
      }, CARD)

    // 第 i 个月份节顶缘相对滚动区顶缘的偏移（对齐 = 0）
    const secAlign = (i) =>
      page.evaluate(
        ({ cardSel, i }) => {
          const cont = document.querySelector(`${cardSel} .overflow-y-auto`)
          const sec = document.querySelectorAll(`${cardSel} .gallery-month`)[i]
          return sec && cont ? sec.getBoundingClientRect().top - cont.getBoundingClientRect().top : null
        },
        { cardSel: CARD, i }
      )

    // 网格与滚动区的 rect 基线（显示前后必须一模一样）
    const rects = () =>
      page.evaluate((cardSel) => {
        const card = document.querySelector(cardSel)
        const cont = card?.querySelector('.overflow-y-auto')
        const grid = card?.querySelector('.gallery-month .gallery-grid')
        const rb = (el) => {
          const b = el.getBoundingClientRect()
          return [b.left, b.top, b.right, b.bottom]
        }
        return { cont: rb(cont), grid: rb(grid) }
      }, CARD)
    const sameRects = (a, b) =>
      a != null && b != null && ['cont', 'grid'].every((k) => a[k].every((v, i) => Math.abs(v - b[k][i]) <= 0.5))

    try {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await goView(page, '图片')
      await page.waitForFunction(
        (cardSel) => document.querySelectorAll(`${cardSel} .gallery-month .gallery-cell`).length > 0,
        { timeout: 20000 },
        CARD
      )
      await sleep(300)

      // 静止：hidden + 布局基线
      let s = await rsnap()
      const before = await rects()
      hit(
        'V9R 静止时刻度条逻辑态 hidden（右缘什么都不显示）',
        s.state === 'hidden' && !s.canClick,
        `state=${s.state} canClick=${s.canClick}`
      )

      // 指针进右缘区（距右缘 ≤ 24px、滚动区上下范围内；放在刻度带下方避免悬停任何一条）
      const mx = s.scroller.right - 12
      const my = s.scroller.bottom - 60
      await page.mouse.move(mx, my, { steps: 3 })
      await page
        .waitForFunction(() => document.querySelector('[data-gallery-rail]')?.getAttribute('data-state') === 'shown', {
          timeout: 3000,
        })
        .catch(() => {})
      s = await rsnap()
      hit(
        'V9R 指针进右缘区：刻度条 shown、可交互',
        s.state === 'shown' && s.canClick,
        `state=${s.state} canClick=${s.canClick}`
      )
      const after = await rects()
      hit(
        'V9R 显示前后网格与滚动区 rect 一模一样（纯透明度、无布局变化）',
        sameRects(before, after),
        JSON.stringify({ before, after })
      )
      hit(
        'V9R 条数 = 月份数（2），当前月 = 第一个月',
        s.ticks.length === 2 && s.ticks[0]?.current === true && s.ticks[1]?.current === false,
        JSON.stringify(s.ticks)
      )

      // 几何：刻度条与各条可交互区的右缘都在滚动条左缘左侧；长刻度左端不进格子区域
      const sbLeft = s.scroller.right - s.sb
      hit(
        'V9R 刻度条与可交互区右缘都在滚动条左缘左侧（不遮滚动条）',
        s.railRect != null && s.railRect.right <= sbLeft - 0.5 && s.ticks.every((t) => t.right <= sbLeft - 0.5),
        `rail.right=${s.railRect?.right} ticks=[${s.ticks.map((t) => t.right).join(', ')}] sbLeft=${sbLeft}`
      )
      hit(
        'V9R 当前月长刻度左端不进格子区域（≥ 网格右缘）',
        s.currentLine != null && s.currentLine.left >= s.gridRight - 0.5,
        `line.left=${s.currentLine?.left} grid.right=${s.gridRight}`
      )

      // 悬停第二条：月份胶囊（文字含年份与「11 月」，没有别的文字）
      const t2 = await page.evaluate(() => {
        const t = document.querySelectorAll('[data-gallery-rail-tick]')[1]
        const b = t.getBoundingClientRect()
        return { x: (b.left + b.right) / 2, y: (b.top + b.bottom) / 2 }
      })
      await page.mouse.move(t2.x, t2.y, { steps: 2 })
      await sleep(150)
      s = await rsnap()
      hit(
        'V9R 悬停第二条：胶囊出现且只含年份与「11 月」',
        s.label != null && s.label.includes('2026') && s.label.includes('11 月'),
        s.label
      )

      // 点击第二条：立即跳月，该月的自带标题整行滚出顶缘（节顶缘在滚动区顶缘上方 40px = 标题行高）
      await page.mouse.click(t2.x, t2.y)
      await sleep(600)
      const align = await secAlign(1)
      const slot = await slotSnap()
      s = await rsnap()
      hit(
        'V9R 点击第二条：该月自带标题整行滚出顶缘（节顶缘在滚动区顶缘上方 40px，±1px）',
        align != null && Math.abs(align + 40) <= 1,
        `align=${align}`
      )
      hit(
        'V9R 跳转后槽位显示 11 月且标签完全可见（与第一个月静止时同一个观感）',
        slot.label != null &&
          slot.label.includes('11 月') &&
          slot.opacity != null &&
          Math.abs(slot.opacity - 1) <= 0.05,
        `label=${slot.label} opacity=${slot.opacity}`
      )
      hit(
        'V9R 跳转后当前月高亮切到第二条',
        s.ticks[1]?.current === true && s.ticks[0]?.current === false,
        JSON.stringify(s.ticks.map((t) => t.current))
      )

      // 点第一条：回顶
      const t1 = await page.evaluate(() => {
        const t = document.querySelectorAll('[data-gallery-rail-tick]')[0]
        const b = t.getBoundingClientRect()
        return { x: (b.left + b.right) / 2, y: (b.top + b.bottom) / 2 }
      })
      await page.mouse.click(t1.x, t1.y)
      await sleep(400)
      s = await rsnap()
      hit(
        'V9R 点第一条：回到顶部（scrollTop = 0、当前月 = 第一个月）',
        s.scrollTop === 0 && s.ticks[0]?.current === true,
        `scrollTop=${s.scrollTop}`
      )

      // 指针移回卡片中间：约 300ms 后 hidden（160ms 缓冲 + 淡出）
      await page.mouse.move(600, (s.scroller.top + s.scroller.bottom) / 2, { steps: 3 })
      await sleep(400)
      s = await rsnap()
      hit(
        'V9R 指针移回卡片中间：约 300ms 后 hidden',
        s.state === 'hidden' && !s.canClick,
        `state=${s.state} canClick=${s.canClick}`
      )

      // 卡片中间 wheel 滚动：滚动触发显示；停约 1.2s 后 hidden
      await page.mouse.wheel({ deltaY: 200 })
      await page
        .waitForFunction(() => document.querySelector('[data-gallery-rail]')?.getAttribute('data-state') === 'shown', {
          timeout: 3000,
        })
        .catch(() => {})
      s = await rsnap()
      hit(
        'V9R 指针在卡片中间滚动：刻度条 shown（滚动触发、指针不在右缘也不可交互）',
        s.state === 'shown' && !s.canClick && s.scrollTop > 0,
        `state=${s.state} canClick=${s.canClick} scrollTop=${s.scrollTop}`
      )
      await sleep(1200)
      s = await rsnap()
      hit('V9R 滚动停止约 1.2s 后 hidden（800ms 显示窗 + 淡出）', s.state === 'hidden', `state=${s.state}`)
      await page.screenshot({ path: tmpShot('views-rail.png') })
    } catch (e) {
      hit('图片页刻度：脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('views-rail-error.png') }).catch(() => {})
    }
  })

  // —— 场景三：回收站页（对着 mock：115 条，默认一页 100） ——
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '回收站页', hit, errors)
    const deletePosts = [] // POST /api/recycle/delete 记录：确认框只许弹、不许发请求
    page.on('request', (req) => {
      try {
        if (new URL(req.url()).pathname === '/api/recycle/delete' && req.method() === 'POST') deletePosts.push(1)
      } catch {
        /* 页面已离开 */
      }
    })

    const rsnap = () =>
      page.evaluate((cardSel) => {
        const card = document.querySelector(cardSel)
        // 页头经 Teleport 进了横幅第 2 行；还原 / 彻底删除在横幅第 3 行的命令栏
        const slot = document.querySelector('[data-view-header-slot]')
        const cmd = document.querySelector('[data-view-command-slot]')
        const head = card?.querySelector('[data-recycle-head]')
        const cont = card?.querySelector('.overflow-y-auto')
        const rows = [...(card?.querySelectorAll('[data-recycle-row]') ?? [])]
        const pills = [...(slot?.querySelectorAll('span') ?? [])]
          .map((s) => s.textContent.replace(/\s+/g, ' ').trim())
          .filter(Boolean)
        return {
          title: slot?.querySelector('h2')?.textContent.trim() ?? null,
          pills,
          selected: pills.find((t) => t.startsWith('已选')) ?? null,
          headCols: [...(head?.querySelectorAll('.recycle-grid > span') ?? [])].map((s) => s.textContent.trim()),
          headLefts: [...(head?.querySelectorAll('.recycle-grid > span') ?? [])].map(
            (s) => s.getBoundingClientRect().left
          ),
          headRights: [...(head?.querySelectorAll('.recycle-grid > span') ?? [])].map(
            (s) => s.getBoundingClientRect().right
          ),
          firstLefts: rows[0] ? [...rows[0].children].map((c) => c.getBoundingClientRect().left) : [],
          firstRights: rows[0] ? [...rows[0].children].map((c) => c.getBoundingClientRect().right) : [],
          rows: rows.length,
          more: [...(card?.querySelectorAll('button') ?? [])].some(
            (b) => b.textContent.replace(/\s+/g, ' ').trim() === '加载更多'
          ),
          actions: [...(cmd?.querySelectorAll('button') ?? [])]
            .filter((b) => ['还原', '彻底删除'].includes(b.textContent.replace(/\s+/g, ' ').trim()))
            .map((b) => ({ t: b.textContent.replace(/\s+/g, ' ').trim(), disabled: b.disabled })),
          headTop: head?.getBoundingClientRect().top ?? null,
          headBg: head ? getComputedStyle(head).backgroundColor : null,
          headInScroller: head ? !!head.closest('.overflow-y-auto') : null,
          scrollTop: cont?.scrollTop ?? 0,
        }
      }, CARD)

    // 某行的剩余天数格（最后一格）：有天数是胶囊 span，null 是「—」
    const remainOf = (name) =>
      page.evaluate(
        (args) => {
          const row = document.querySelector(`${args.cardSel} [data-recycle-row][title="${args.name}"]`)
          if (!row) return null
          const cell = row.lastElementChild
          const pill = cell.querySelector('span')
          return { text: cell.textContent.trim(), cls: pill?.getAttribute('class') ?? '' }
        },
        { cardSel: CARD, name }
      )

    try {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await goView(page, '回收站')
      await page.waitForFunction(
        (cardSel) => document.querySelectorAll(`${cardSel} [data-recycle-row]`).length > 0,
        { timeout: 20000 },
        CARD
      )
      await sleep(200)
      let s = await rsnap()
      hit('V10 页头标题「回收站」', s.title === '回收站', s.title)
      hit('V10 数量胶囊「100 项」（默认一页 100）', s.pills.includes('100 项'), JSON.stringify(s.pills))
      hit('V11 行数 = 100', s.rows === 100, `实际 ${s.rows}`)
      hit(
        'V12 列头四列：名称 / 大小 / 删除时间 / 剩余',
        s.headCols.join(',') === '名称,大小,删除时间,剩余',
        s.headCols.join(',')
      )
      hit(
        'V12 列头是滚动区外的固定行，且没有自己的底色',
        s.headInScroller === false && s.headBg === 'rgba(0, 0, 0, 0)',
        `inScroller=${s.headInScroller} bg=${s.headBg}`
      )
      const skew =
        s.headLefts.length === 4 && s.firstLefts.length === 4
          ? Math.max(...s.headLefts.map((l, i) => Math.abs(l - s.firstLefts[i])))
          : NaN
      hit('V13 列头与第一行的四列左缘逐列相等', skew <= 1, `最大偏差 ${skew.toFixed(2)}px`)
      const skewR =
        s.headRights.length === 4 && s.firstRights.length === 4
          ? Math.max(...s.headRights.map((l, i) => Math.abs(l - s.firstRights[i])))
          : NaN
      hit('V13 列头与第一行的四列右缘也逐列相等（列头补齐了滚动条宽度）', skewR <= 1, `最大偏差 ${skewR.toFixed(2)}px`)
      await page.screenshot({ path: tmpShot('views-recycle.png') })

      // 滚动后列头纹丝不动（固定行不随行滚），行从它下方穿过
      await page.evaluate((cardSel) => {
        const cont = document.querySelector(`${cardSel} .overflow-y-auto`)
        if (cont) cont.scrollTop = 300
      }, CARD)
      await sleep(200)
      const s2 = await rsnap()
      hit(
        'V13 滚动后列头位置不变',
        s.headTop != null && s2.headTop != null && Math.abs(s.headTop - s2.headTop) <= 1 && s2.scrollTop > 0,
        `before=${s.headTop} after=${s2.headTop} scrollTop=${s2.scrollTop}`
      )
      await page.evaluate((cardSel) => {
        const cont = document.querySelector(`${cardSel} .overflow-y-auto`)
        if (cont) cont.scrollTop = 0
      }, CARD)
      await sleep(100)

      // 选择：点第一行 → 「已选 1 项」、动作按钮可用
      const row = await page.$(`${CARD} [data-recycle-row]`)
      const rb = await row.boundingBox()
      await page.mouse.click(rb.x + rb.width / 2, rb.y + rb.height / 2)
      s = await waitFor(rsnap, (x) => x.selected === '已选 1 项', '点一行选中')
      hit('V14 点一行：出现「已选 1 项」', s.selected === '已选 1 项', s.selected)
      hit(
        'V14 选中后「还原」「彻底删除」可用',
        s.actions.length === 2 && s.actions.every((a) => !a.disabled),
        JSON.stringify(s.actions)
      )

      // Ctrl+A 全选：键盘事件要焦点在滚动容器上才会到达视图的 keydown 处理器
      await page.evaluate((cardSel) => document.querySelector(`${cardSel} .overflow-y-auto`)?.focus(), CARD)
      await page.keyboard.down('Control')
      await page.keyboard.press('a')
      await page.keyboard.up('Control')
      s = await waitFor(rsnap, (x) => x.selected === '已选 100 项', 'Ctrl+A 全选')
      hit('V15 Ctrl+A：全选 100 项', s.selected === '已选 100 项', s.selected)

      // 点第一行左侧 12px 的空白（行列表的内边距，属于包裹层而不是行）→ 选区清空
      await page.mouse.click(rb.x - 6, rb.y + rb.height / 2)
      s = await waitFor(rsnap, (x) => x.selected === null, '点空白清除选区')
      hit('V16 点空白处：「已选」消失', s.selected === null, s.selected)

      // 游标翻页：mock 共 115 条，加载更多后到头、按钮消失
      await page.evaluate((cardSel) => {
        const btn = [...document.querySelector(cardSel).querySelectorAll('button')].find(
          (b) => b.textContent.replace(/\s+/g, ' ').trim() === '加载更多'
        )
        if (!btn) throw new Error('找不到按钮：加载更多')
        btn.click()
      }, CARD)
      s = await waitFor(rsnap, (x) => x.rows === 115, '加载更多')
      hit('V17 「加载更多」后行数 = 115', s.rows === 115, `实际 ${s.rows}`)
      hit('V17 数量胶囊变「115 项」', s.pills.includes('115 项'), JSON.stringify(s.pills))
      hit('V17 没有更多页：「加载更多」消失', !s.more)

      // 剩余天数胶囊分档：1~7 警示色、>7 灰、null 显示「—」（mock 的具名条目里都有）
      const r3 = await remainOf('旧项目归档')
      hit(
        'V18 remaining_days=3 的行：胶囊「3 天」带警示色',
        r3 != null && r3.text === '3 天' && r3.cls.includes('text-warning'),
        JSON.stringify(r3)
      )
      const r13 = await remainOf('demo-old.mp3')
      hit(
        'V18 remaining_days=13 的行：胶囊「13 天」为灰色档',
        r13 != null && r13.text === '13 天' && r13.cls.includes('text-dim') && !r13.cls.includes('text-warning'),
        JSON.stringify(r13)
      )
      const rnull = await remainOf('壁纸-旧.webp')
      hit(
        'V18 remaining_days=null 的行：显示「—」',
        rnull != null && rnull.text === '—' && rnull.cls.includes('text-faint'),
        JSON.stringify(rnull)
      )
      await page.screenshot({ path: tmpShot('views-recycle-more.png') })

      // Delete 只验证「会弹确认框」：Esc 关掉，绝不点「彻底删除」，也不发删除请求
      await page.evaluate((cardSel) => {
        const r = document.querySelector(`${cardSel} [data-recycle-row][title="旧项目归档"]`)
        if (!r) throw new Error('找不到行：旧项目归档')
        r.click()
        document.querySelector(`${cardSel} .overflow-y-auto`)?.focus()
      }, CARD)
      await page.keyboard.press('Delete')
      const confirmShown = await page
        .waitForFunction(
          () => [...document.querySelectorAll('h2')].some((h) => h.textContent.includes('彻底删除 1 项')),
          { timeout: 5000 }
        )
        .then(
          () => true,
          () => false
        )
      hit('V19 Delete 弹「彻底删除 1 项？」确认框', confirmShown)
      await page.screenshot({ path: tmpShot('views-recycle-confirm.png') })
      await page.keyboard.press('Escape')
      await page.waitForFunction(
        () => ![...document.querySelectorAll('h2')].some((h) => h.textContent.includes('彻底删除 1 项')),
        { timeout: 5000 }
      )
      hit('V19 Esc 关掉确认框，未发删除请求', deletePosts.length === 0, `删除请求 ${deletePosts.length} 次`)
    } catch (e) {
      hit('回收站页：脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('views-recycle-error.png') }).catch(() => {})
    }
  })

  // —— 场景四：还原 / 彻底删除接「操作进度」弹窗（拦截 /api/recycle* 造假数据 + 可控延迟） ——
  // 做法照「操作进度弹窗」一节（withProgressPage）：假数据、延迟与失败可控、toast 采集，
  // 不碰 mock 的 115 条。截图统一落 OP_SHOT_DIR（环境变量可改），命名 recycle-progress-*.png。
  mkdirSync(OP_SHOT_DIR, { recursive: true })
  const recycleFake = (n) =>
    Array.from({ length: n }, (_, i) => ({
      id: `rc-${String(i + 1).padStart(4, '0')}`,
      name: `回收项-${String(i + 1).padStart(3, '0')}.txt`,
      is_dir: false,
      size: 1024,
      trashed_at: '2026-12-20 10:00:00',
      remaining_days: 13,
    }))

  async function withRecyclePage(tag, count, run) {
    await withFreshContext(browser, async (ctx) => {
      const page = await ctx.newPage()
      await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
      // 本场景会故意让一批还原回 500：这类「资源加载失败」的 console 噪音不进全局失败
      page.on('pageerror', (err) => {
        errors.push(`[pageerror][${tag}] ${String(err.message ?? err).slice(0, 200)}`)
        hit(`${tag}：页面没有未捕获的异常`, false, String(err).slice(0, 160))
      })
      page.on('console', (msg) => {
        if (msg.type() !== 'error') return
        if (/Failed to load resource.*status of (4\d\d|500)/.test(msg.text())) return
        errors.push(`[console.error][${tag}] ${msg.text()}`)
      })
      await page.evaluateOnNewDocument(PAGE_INJECT)
      const calls = { restore: [], del: [] }
      // failBatchAt：第几个还原批次回 500（1 起）；restoreDelay / deleteDelay：每批延迟
      const conf = { restoreDelay: 0, deleteDelay: 0, failBatchAt: null }
      page.setRequestInterception(true)
      page.on('request', (req) => {
        const url = new URL(req.url())
        const p = url.pathname
        try {
          if (p === '/api/recycle' && req.method() === 'GET') {
            // 一页给全量：列表页按 next_cursor=null 处理，不会去翻页
            return setTimeout(() => {
              try {
                req.respond({
                  status: 200,
                  contentType: 'application/json',
                  body: JSON.stringify({ items: recycleFake(count), next_cursor: null }),
                })
              } catch {
                /* 页面已离开，响应无人接 */
              }
            }, 60)
          }
          if (p === '/api/recycle/restore' && req.method() === 'POST') {
            let ids = []
            try {
              ids = JSON.parse(req.postData() ?? '{}').ids ?? []
            } catch {
              /* 按「没有清单」处理，由切批断言报告 */
            }
            const fail = conf.failBatchAt != null && calls.restore.length + 1 === conf.failBatchAt
            calls.restore.push({ ids, t: Date.now() })
            return setTimeout(() => {
              try {
                if (fail)
                  return req.respond({
                    status: 500,
                    contentType: 'application/json',
                    body: JSON.stringify({ code: 'server_error', message: '云端暂时不可用，请稍后再试' }),
                  })
                req.respond({
                  status: 200,
                  contentType: 'application/json',
                  body: JSON.stringify({ ok: true, task_id: null }),
                })
              } catch {
                /* 页面已离开 */
              }
            }, conf.restoreDelay)
          }
          if (p === '/api/recycle/delete' && req.method() === 'POST') {
            let ids = []
            try {
              ids = JSON.parse(req.postData() ?? '{}').ids ?? []
            } catch {
              /* 按「没有清单」处理，由切批断言报告 */
            }
            calls.del.push({ ids, t: Date.now() })
            return setTimeout(() => {
              try {
                req.respond({
                  status: 200,
                  contentType: 'application/json',
                  body: JSON.stringify({ ok: true, task_id: null }),
                })
              } catch {
                /* 页面已离开 */
              }
            }, conf.deleteDelay)
          }
        } catch {
          /* 页面已离开 */
        }
        return req.continue()
      })

      const h = {
        page,
        calls,
        conf,
        toastMax: () => page.evaluate(() => window.__toastMax),
        shot: (name) => page.screenshot({ path: resolve(OP_SHOT_DIR, name) }).catch(() => {}),
      }
      try {
        await run(h)
      } catch (e) {
        hit(`${tag}：脚本执行中断`, false, String(e).slice(0, 300))
        await h.shot(`recycle-progress-${tag}-error.png`)
      }
    })
  }

  // 进回收站页并等首屏行出来
  async function gotoRecycle(h) {
    await h.page.goto(BASE + '/', { waitUntil: 'domcontentloaded', timeout: 90000 })
    await goView(h.page, '回收站')
    await h.page.waitForFunction(
      () => document.querySelectorAll('main > div.cirrus-glass [data-recycle-row]').length > 0,
      { timeout: 20000 }
    )
    await sleep(200)
  }
  const recycleRows = (h) =>
    h.page.evaluate(() => document.querySelectorAll('main > div.cirrus-glass [data-recycle-row]').length)
  const recyclePill = (h) =>
    h.page.evaluate(() => {
      const slot = document.querySelector('[data-view-header-slot]')
      const pill = [...(slot?.querySelectorAll('span') ?? [])].find((s) => s.textContent.includes('已选'))
      return pill?.textContent.replace(/\s+/g, ' ').trim() ?? null
    })
  const recycleActions = (h) =>
    h.page.evaluate(() => {
      const cmd = document.querySelector('[data-view-command-slot]')
      const find = (t) =>
        [...(cmd?.querySelectorAll('button') ?? [])].find((b) => b.textContent.replace(/\s+/g, ' ').trim() === t)
      return { restore: find('还原')?.disabled ?? null, del: find('彻底删除')?.disabled ?? null }
    })
  // 全选（键盘事件要焦点在滚动容器上才会到达视图的 keydown 处理器）
  async function recycleSelectAll(h) {
    await h.page.evaluate(() => document.querySelector('main > div.cirrus-glass .overflow-y-auto')?.focus())
    await h.page.keyboard.down('Control')
    await h.page.keyboard.press('a')
    await h.page.keyboard.up('Control')
    await waitFor(
      () => recyclePill(h),
      (v) => v != null,
      '出现「已选」胶囊'
    )
  }
  const clickRecycleAction = (h, label) =>
    h.page.evaluate((t) => {
      const b = [...document.querySelectorAll('[data-view-command-slot] button')].find(
        (x) => x.textContent.replace(/\s+/g, ' ').trim() === t
      )
      if (!b) throw new Error(`找不到命令栏按钮：${t}`)
      b.click()
    }, label)
  // 操作进度弹窗的快照（不存在 = null）；与「操作进度弹窗」一节同款
  const recycleOpSnap = (h) =>
    h.page.evaluate(() => {
      const root = document.querySelector('[data-op-progress]')
      if (!root) return null
      const fill = document.querySelector('[data-op-fill]')
      const count = document.querySelector('[data-op-count]')
      const titleEl = root.closest('.cirrus-glass-strong')?.querySelector('h2')
      return {
        title: titleEl?.textContent.trim() ?? '',
        count: count?.textContent.trim() ?? null,
        width: fill ? parseFloat(fill.style.width) : null,
        indet: !!document.querySelector('.op-indet'),
        cancel: !!document.querySelector('[data-op-cancel]'),
        close: !!document.querySelector('[data-op-close]'),
        fail: document.querySelector('[data-op-fail]')?.textContent.trim() ?? null,
        reason: document.querySelector('[data-op-fail-reason]')?.textContent.trim() ?? null,
      }
    })
  // 等包含子串的第一条 toast（PAGE_INJECT 记录每条文案出现过的最大同时条数）
  async function recycleToastContaining(h, sub, timeout = 8000) {
    const end = Date.now() + timeout
    while (Date.now() < end) {
      const m = await h.toastMax()
      const key = Object.keys(m).find((k) => k.includes(sub))
      if (key) return { key, max: m[key] }
      await sleep(80)
    }
    return null
  }

  // V20 还原 250 项（3 批 100+100+50）：标题 / 计数按批推进且单调 / 行随批消失 / 自动关 / 提示
  await withRecyclePage('V20', 250, async (h) => {
    h.conf.restoreDelay = 300
    await gotoRecycle(h)
    await recycleSelectAll(h)
    await clickRecycleAction(h, '还原')
    const snap = await waitFor(
      () => recycleOpSnap(h),
      (s) => !!s,
      '还原的进度弹窗出现',
      10000
    )
    hit('V20 弹窗标题「还原 250 项」', snap.title === '还原 250 项', snap.title)
    hit('V20 可取消（有取消按钮、无关闭）', snap.cancel && !snap.close, JSON.stringify(snap))
    // 采样到弹窗关闭：计数按批推进（100/200/250）且单调不减、行数只减不增
    let okMono = true
    let grew = false
    let lastK = 0
    let lastRows = 250
    let shot = false
    const end = Date.now() + 20000
    while (Date.now() < end) {
      const s = await recycleOpSnap(h)
      if (!s) break
      const k = s.count ? parseInt(s.count, 10) : 0
      const n = await recycleRows(h)
      if (k < lastK || n > lastRows) okMono = false
      if (k > lastK) grew = true
      lastK = k
      lastRows = n
      if (!shot && k >= 100) {
        shot = true
        await h.shot('recycle-progress-restore.png')
      }
      await sleep(60)
    }
    hit('V20 计数按批推进且单调不减、行随批消失', okMono && grew, `末次 k=${lastK} 行=${lastRows}`)
    hit('V20 中途截图（还原进行到一半）', shot, shot ? '已截' : '没截到')
    await waitFor(
      () => recycleOpSnap(h),
      (s) => s === null,
      '结束后弹窗自动关闭',
      10000
    )
    const t = await recycleToastContaining(h, '已还原 250 项')
    hit('V20 提示「已还原 250 项」', !!t, JSON.stringify(await h.toastMax()))
    hit('V20 行全部消失', (await recycleRows(h)) === 0, `剩 ${await recycleRows(h)}`)
    const sizes = h.calls.restore.map((c) => c.ids.length)
    hit(
      'V20 按 100/100/50 切批（3 个请求）',
      h.calls.restore.length === 3 && sizes.join(',') === '100,100,50',
      JSON.stringify(sizes)
    )
  })

  // V21 彻底删除 120 项（2 批 100+20）：确认框 → 立即关框 → 进度弹窗接管 → 行消失 → 提示
  await withRecyclePage('V21', 120, async (h) => {
    h.conf.deleteDelay = 300
    await gotoRecycle(h)
    await recycleSelectAll(h)
    await h.page.keyboard.press('Delete')
    await h.page.waitForFunction(
      () => [...document.querySelectorAll('h2')].some((x) => x.textContent.includes('彻底删除 120 项？')),
      { timeout: 10000 }
    )
    hit('V21 Delete 弹「彻底删除 120 项？」确认框', true)
    // 确认按钮在弹窗容器里（命令栏同名按钮不在 .cirrus-glass-strong 里）
    await h.page.evaluate(() => {
      const b = [...document.querySelectorAll('.cirrus-glass-strong button')].find(
        (x) => x.textContent.trim() === '彻底删除'
      )
      b?.click()
    })
    // 确认框立即关（不等批量跑完），进度弹窗 400ms 后接管
    await waitFor(
      () =>
        h.page.evaluate(
          () => ![...document.querySelectorAll('h2')].some((x) => x.textContent.includes('彻底删除 120 项？'))
        ),
      (v) => v,
      '确认框确认后立即关闭',
      5000
    )
    hit('V21 确认后确认框立即关闭（不等批量跑完）', true)
    const snap = await waitFor(
      () => recycleOpSnap(h),
      (s) => !!s,
      '删除的进度弹窗出现',
      10000
    )
    hit('V21 弹窗标题「彻底删除 120 项」', snap.title === '彻底删除 120 项', snap.title)
    await waitFor(
      () => recycleOpSnap(h),
      (s) => s === null,
      '删除结束弹窗自动关闭',
      15000
    )
    const t = await recycleToastContaining(h, '已彻底删除 120 项')
    hit('V21 提示「已彻底删除 120 项」', !!t, JSON.stringify(await h.toastMax()))
    hit('V21 行全部消失', (await recycleRows(h)) === 0, `剩 ${await recycleRows(h)}`)
    const sizes = h.calls.del.map((c) => c.ids.length)
    hit(
      'V21 按 100/20 切批（2 个请求）',
      h.calls.del.length === 2 && sizes.join(',') === '100,20',
      JSON.stringify(sizes)
    )
  })

  // V22/V24 还原 250 项、每批 1200ms：运行中命令栏按钮禁用；点「取消」立刻关窗、
  // 不再发新批、在途那批照常结算并计入提示，剩余行留在列表里
  await withRecyclePage('V22', 250, async (h) => {
    h.conf.restoreDelay = 1200
    await gotoRecycle(h)
    await recycleSelectAll(h)
    const idle = await recycleActions(h)
    hit('V24 动作前「还原」「彻底删除」可用', idle.restore === false && idle.del === false, JSON.stringify(idle))
    await clickRecycleAction(h, '还原')
    await waitFor(
      () => recycleOpSnap(h),
      (s) => !!s,
      '还原的进度弹窗出现',
      10000
    )
    // 弹窗出现（400ms）时第一批仍在途：选区未动，两按钮只因 busy 禁用
    const dis = await recycleActions(h)
    const pill = await recyclePill(h)
    hit(
      'V24 运行中命令栏两按钮 disabled（选区未动仍禁用）',
      dis.restore === true && dis.del === true && pill === '已选 250 项',
      JSON.stringify({ dis, pill })
    )
    await h.page.evaluate(() => document.querySelector('[data-op-cancel]')?.click())
    // 取消 = 立刻关窗：不等在途的第一批（它还要约 800ms 才结算）
    await sleep(300)
    const goneAt = (await recycleOpSnap(h)) === null
    hit('V22 点「取消」后弹窗立刻关闭（不等在途批次）', goneAt, goneAt ? '' : '300ms 后弹窗还在')
    const after = h.calls.restore.length
    await sleep(600)
    const later = h.calls.restore.length
    hit('V22 取消后不再发新一批', after === 1 && later === 1, `取消时 ${after} → 0.6s 后 ${later}`)
    // 在途那批照常结算并移行：提示「已还原 100 项，已取消」
    const t = await recycleToastContaining(h, '已还原 100 项，已取消', 15000)
    hit('V22 在途批次照常结算，提示「已还原 100 项，已取消」', !!t, JSON.stringify(await h.toastMax()))
    hit('V22 已成功的批已移除、剩余 150 行还在', (await recycleRows(h)) === 150, `剩 ${await recycleRows(h)}`)
  })

  // V23 第二批（100 个）回 500：弹窗停留显示条目数与原因、按钮「关闭」、不补任何 toast；
  // 点「关闭」收尾——首批与末批已移行，失败批的 100 行留下，也不报成功
  await withRecyclePage('V23', 250, async (h) => {
    h.conf.restoreDelay = 260
    h.conf.failBatchAt = 2
    await gotoRecycle(h)
    await recycleSelectAll(h)
    await clickRecycleAction(h, '还原')
    const failSnap = await waitFor(
      () => recycleOpSnap(h),
      (s) => !!s && !!s.fail,
      '失败停留态出现',
      20000
    )
    hit('V23 失败行显示条目数「100 项还原失败」', failSnap.fail === '100 项还原失败', failSnap.fail ?? '缺')
    hit('V23 显示第一条失败原因', (failSnap.reason ?? '').includes('云端'), failSnap.reason ?? '缺')
    hit('V23 按钮变「关闭」、没有取消', !!failSnap.close && !failSnap.cancel, JSON.stringify(failSnap))
    await h.shot('recycle-progress-fail.png')
    const toasts = Object.keys(await h.toastMax())
    hit(
      'V23 停留态已显示失败汇总，不再补失败 toast',
      !toasts.some((k) => k.includes('失败') || k.includes('云端')),
      JSON.stringify(toasts)
    )
    await h.page.evaluate(() => document.querySelector('[data-op-close]')?.click())
    await waitFor(
      () => recycleOpSnap(h),
      (s) => s === null,
      '点「关闭」后弹窗关闭',
      10000
    )
    hit('V23 有失败不报成功提示', !toasts.some((k) => k.includes('已还原')), JSON.stringify(toasts))
    hit(
      'V23 失败批的 100 行还在（250 − 首批 100 − 末批 50）',
      (await recycleRows(h)) === 100,
      `剩 ${await recycleRows(h)}`
    )
  })

  // V25 瞬完（接口零延迟）：弹窗从未出现，照常提示
  await withRecyclePage('V25', 8, async (h) => {
    await gotoRecycle(h)
    await recycleSelectAll(h)
    await clickRecycleAction(h, '还原')
    let appeared = false
    const end = Date.now() + 700
    while (Date.now() < end) {
      if (await recycleOpSnap(h)) {
        appeared = true
        break
      }
      await sleep(40)
    }
    hit('V25 瞬完弹窗从未出现', !appeared, appeared ? '弹窗出现过' : '')
    const t = await recycleToastContaining(h, '已还原 8 项')
    hit('V25 照常提示「已还原 8 项」', !!t, JSON.stringify(await h.toastMax()))
    hit('V25 行全部消失', (await recycleRows(h)) === 0, `剩 ${await recycleRows(h)}`)
  })

  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第七节：账号管理（SettingsView 账号卡） ----------
// 对 mock 验证设置页账号的增删改全流程（mock 的账号是内存态，重启即清空）。
// 账号模型：全局的「名字 + 密码 + 根文件夹 + 一组权限」；权限胶囊即点即存，
// 隐含项由后端补齐后界面回填（dav-write ⇒ dav-read，web-delete ⇒ web-upload ⇒ web）。
// mock 里有种子账号 demoUser（权限全有，含兼容别名 web-manage——界面不再展示「管理」胶囊）；
// 用例的名字带随机后缀，连跑两遍互不冲突。
// - 重名 / 空密码的负向用例会真的收到 400，wireErrors 的 ignore4xx 把这类资源错误
//   当预期噪音过滤；
// - DOM 部分之后还有接口级护栏（没有 WebDAV 账号时开启被拒、开启时删最后一个 WebDAV
//   账号被拒），会临时撤掉全部账号的 WebDAV 权限并开关服务，节末恢复进入本节时的状态；
// - 节末按名字前缀清理本节创建的账号（走接口），成败不影响断言。
async function accountsSection(browser, check, errors) {
  console.log('—— 回归：账号管理 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '账号管理', hit, errors, { ignore4xx: true })

    const suffix = Math.random().toString(36).slice(2, 8)
    const alice = `wdtest-a-${suffix}`
    const bob = `wdtest-b-${suffix}`
    const prefix = 'wdtest-'

    // 权限胶囊（四级：读/写/覆盖改/删除），勾选 = 胶囊按钮里有对勾 svg；用 data-perm 定位
    const CAPS = ['read', 'write', 'overwrite', 'delete']

    // 记录打到 /api/system/accounts 的请求（即存断言用），其余放行
    const accountRequests = [] // { method, id, body }
    // 同接口的应答状态（负向用例断言「请求真的被 400 拒了」，不依赖 toast 文案）
    const accountResponses = [] // { method, status }
    page.setRequestInterception(true)
    page.on('request', (req) => {
      const url = new URL(req.url())
      if (url.pathname.startsWith('/api/system/accounts')) {
        let body = null
        try {
          body = JSON.parse(req.postData() ?? 'null')
        } catch {
          body = null
        }
        accountRequests.push({ method: req.method(), id: decodeURIComponent(url.pathname.split('/').pop()), body })
      }
      return req.continue()
    })
    page.on('response', (res) => {
      try {
        const url = new URL(res.url())
        if (url.pathname.startsWith('/api/system/accounts'))
          accountResponses.push({ method: res.request().method(), status: res.status() })
      } catch {
        /* 页面已离开 */
      }
    })
    const waitLastReq = (pred, label) =>
      waitFor(
        async () => accountRequests[accountRequests.length - 1] ?? null,
        (r) => !!r && pred(r),
        label
      )
    // 最后一次写请求（POST / PUT）：保存成功后界面会重拉列表，「最后一次请求」
    // 几乎总是那次 GET，断言请求体必须从写请求里找
    const lastWrite = () =>
      [...accountRequests].reverse().find((r) => r.method === 'POST' || r.method === 'PUT') ?? null

    // 设置页两列面板 + 弹窗栈状态快照：按 data-settings-group 锚点定位面板（WebDAV = 服务
    // 开关；账号 = 账号列表），顶层弹窗 = div.z-[70] 的最后一个（Teleport 按打开顺序
    // append）。rows 是账号列表里的等宽名字 span 及该行的权限胶囊勾选状态；
    // pwInputs / checkCount 锁定「账号面板没有密码输入框与任何勾选框（只读勾选已删）」；
    // numberInputs / publicCheck 锁定「端口输入框与公网访问勾选已删」；
    // saveBtns 数主页面（排除弹窗）的「保存」按钮——全部即存后应为 0。
    const snap = () =>
      page.evaluate((capTitles) => {
        const panel = (g) => document.querySelector(`[data-settings-group="${g}"]`)
        const dav = panel('dav-users')
        const wd = panel('webdav')
        const modals = [...document.querySelectorAll('div.z-\\[70\\]')]
        const grid = document.querySelector('[data-settings-group]')?.closest('.grid')
        return {
          titles: modals.map((m) => m.querySelector('h2')?.textContent.trim() ?? null),
          groups: [...document.querySelectorAll('[data-settings-group]')].map((el) =>
            el.getAttribute('data-settings-group')
          ),
          cols: grid
            ? [...grid.children].map((col) => [...col.children].map((el) => el.getAttribute('data-settings-group')))
            : null,
          davExists: !!dav,
          addBtn: dav
            ? [...dav.querySelectorAll('button')].some((b) => b.textContent.replace(/\s+/g, ' ').trim() === '添加账号')
            : false,
          rows: dav
            ? [...dav.querySelectorAll('span.font-mono')].map((s) => {
                // 行容器 = 所属的 [data-settings-row]：名字与胶囊分处两个兄弟 div，
                // span 的 closest('div') 只罩住名字 / 编辑 / 删除那一层
                const row = s.closest('[data-settings-row]')
                const capBtn = (t) => [...row.querySelectorAll('button[data-perm]')].find((b) => b.dataset.perm === t)
                const caps = {}
                for (const t of capTitles) caps[t] = capBtn(t) ? !!capBtn(t).querySelector('svg') : null
                return {
                  name: s.textContent.trim(),
                  caps,
                  // 行内即存在途时整行胶囊禁用（乐观更新先行、PUT 回填在后）
                  busy: capTitles.some((t) => capBtn(t)?.disabled === true),
                }
              })
            : [],
          pwInputs: dav ? dav.querySelectorAll('input[type="password"]').length : -1,
          checkCount: dav ? dav.querySelectorAll('input[type="checkbox"]').length : -1,
          numberInputs:
            (dav ? dav.querySelectorAll('input[type="number"]').length : 0) +
            (wd ? wd.querySelectorAll('input[type="number"]').length : 0),
          publicCheck: (dav?.textContent ?? '').includes('公网访问') || (wd?.textContent ?? '').includes('公网访问'),
          enabledToggle: wd ? !!wd.querySelector('input[type="checkbox"]') : false,
          cardText: dav ? dav.textContent.replace(/\s+/g, '') : '',
          emptyHint: dav ? dav.textContent.includes('没有账号') : false,
          saveBtns: [...document.querySelectorAll('button')].filter(
            (b) => !b.closest('div.z-\\[70\\]') && b.textContent.replace(/\s+/g, '').trim() === '保存'
          ).length,
          footerText: document.body.innerText.includes('仅监听 127.0.0.1'),
        }
      }, CAPS)
    const capsOfRow = (s, name) => s.rows.find((r) => r.name === name)?.caps ?? null
    // 行内即存（乐观更新）在途时整行胶囊禁用；等它落定再点下一颗，否则点击被吞掉
    const busyOfRow = (s, name) => s.rows.find((r) => r.name === name)?.busy ?? null

    // 面板里找按钮（按去空白后的文字）并点击
    async function panelButton(group, text) {
      const ok = await page.evaluate(
        ([g, t]) => {
          const panel = document.querySelector(`[data-settings-group="${g}"]`)
          const btn = panel
            ? [...panel.querySelectorAll('button')].find((b) => b.textContent.replace(/\s+/g, ' ').trim() === t)
            : null
          if (!btn) return false
          btn.click()
          return true
        },
        [group, text]
      )
      if (!ok) throw new Error(`面板 ${group} 里找不到按钮：${text}`)
    }

    // 在顶层弹窗里点按钮（按文字或 title 找）
    async function modalButton(text) {
      const ok = await page.evaluate((t) => {
        const modals = [...document.querySelectorAll('div.z-\\[70\\]')]
        const m = modals[modals.length - 1]
        const btn = m
          ? [...m.querySelectorAll('button')].find(
              (b) => b.textContent.replace(/\s+/g, ' ').trim() === t || b.title === t
            )
          : null
        if (!btn) return false
        btn.click()
        return true
      }, text)
      if (!ok) throw new Error(`弹窗里找不到按钮：${text}`)
    }

    // 填顶层弹窗的表单：null 的字段不动（顺序：名称 / 密码 / 根文件夹 + 权限胶囊）。
    // perms 的键是胶囊 title、值是期望的勾选状态——胶囊是切换按钮，先读当前状态再决定点不点。
    // 连点必须隔开一轮渲染：胶囊每次 toggle 读的都是 props.modelValue，Vue 还没把上一次
    // 的 emit 刷回 props 时同拍连点会互相覆盖（实测踩过：同拍点「写」「网页」只剩最后一个）。
    async function fillModal(fields) {
      await page.evaluate(async (f) => {
        const modals = [...document.querySelectorAll('div.z-\\[70\\]')]
        const m = modals[modals.length - 1]
        const texts = [...m.querySelectorAll('input[type="text"]')]
        const set = (el, val) => {
          el.value = val
          el.dispatchEvent(new Event('input', { bubbles: true }))
        }
        if (f.name !== null) set(texts[0], f.name)
        if (f.password !== null) set(m.querySelector('input[type="password"]'), f.password)
        if (f.root !== null) set(texts[1], f.root)
        for (const [title, want] of Object.entries(f.perms ?? {})) {
          const btn = [...m.querySelectorAll('button[data-perm]')].find((b) => b.dataset.perm === title)
          if (!btn) throw new Error(`找不到权限胶囊：${title}`)
          if (!!btn.querySelector('svg') !== want) {
            btn.click()
            await new Promise((r) => setTimeout(r, 0))
          }
        }
      }, fields)
    }

    // 顶层弹窗里权限胶囊的当前勾选状态
    const modalCaps = () =>
      page.evaluate((capTitles) => {
        const modals = [...document.querySelectorAll('div.z-\\[70\\]')]
        const m = modals[modals.length - 1]
        const out = {}
        for (const t of capTitles) {
          const btn = [...(m?.querySelectorAll('button[data-perm]') ?? [])].find((b) => b.dataset.perm === t)
          out[t] = btn ? !!btn.querySelector('svg') : null
        }
        return out
      }, CAPS)

    // 点某一行（按用户名找）行尾的 icon-btn（title = 编辑 / 删除）
    async function rowButton(userName, title) {
      const ok = await page.evaluate(
        ([n, t]) => {
          const dav = document.querySelector('[data-settings-group="dav-users"]')
          const span = dav ? [...dav.querySelectorAll('span.font-mono')].find((s) => s.textContent.trim() === n) : null
          const btn = span
            ? [...span.closest('[data-settings-row]').querySelectorAll('button')].find((b) => b.title === t)
            : null
          if (!btn) return false
          btn.click()
          return true
        },
        [userName, title]
      )
      if (!ok) throw new Error(`行 ${userName} 里找不到按钮：${title}`)
    }

    // 点某一行（按用户名找）里的权限胶囊（行内即存）
    async function rowCapsule(userName, title) {
      const ok = await page.evaluate(
        ([n, t]) => {
          const dav = document.querySelector('[data-settings-group="dav-users"]')
          const span = dav ? [...dav.querySelectorAll('span.font-mono')].find((s) => s.textContent.trim() === n) : null
          const btn = span
            ? [...span.closest('[data-settings-row]').querySelectorAll('button[data-perm]')].find(
                (b) => b.dataset.perm === t
              )
            : null
          if (!btn) return false
          btn.click()
          return true
        },
        [userName, title]
      )
      if (!ok) throw new Error(`行 ${userName} 里找不到权限胶囊：${title}`)
    }

    // 顶层确认框的标题与正文段落（message + detail）
    const confirmSnap = () =>
      page.evaluate(() => {
        const modals = [...document.querySelectorAll('div.z-\\[70\\]')]
        const m = modals[modals.length - 1]
        return {
          title: m?.querySelector('h2')?.textContent.trim() ?? null,
          ps: [...(m?.querySelectorAll('p') ?? [])].map((p) => p.textContent.trim()),
        }
      })

    const openAdd = () => panelButton('dav-users', '添加账号')

    // 清理：删掉本节创建的测试账号（按名字前缀），尽力而为
    async function cleanup() {
      const n = await page.evaluate(async (p) => {
        try {
          const st = await fetch('/api/system/accounts').then((r) => r.json())
          const ids = (st.accounts ?? []).filter((a) => a.name.startsWith(p)).map((a) => a.id)
          for (const id of ids) {
            await fetch('/api/system/accounts/delete', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ id }),
            })
          }
          return ids.length
        } catch {
          return -1
        }
      }, prefix)
      console.log(`[清理] 删除测试账号 ${n} 个`)
    }

    try {
      // 进设置页，等七个分组面板出现（WebDAV 面板的服务开关就绪）
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await page.evaluate(() => {
        const btn = document.querySelector('aside nav button[title="设置"]')
        if (!btn) throw new Error('找不到侧栏入口：设置')
        btn.click()
      })
      await waitFor(snap, (s) => s.davExists && s.addBtn && s.enabledToggle, '设置页面板出现')
      let s = await snap()
      hit(
        'W0a 七个分组面板都在（锚点齐全）',
        s.groups.join() === 'general,appearance,account,system,network,webdav,dav-users',
        JSON.stringify(s.groups)
      )
      hit(
        'W0b 左列与右列的分组顺序正确',
        s.cols?.[0]?.join() === 'general,appearance,account,system' &&
          s.cols?.[1]?.join() === 'network,webdav,dav-users',
        JSON.stringify(s.cols)
      )
      hit('W0c 页脚「仅监听 127.0.0.1」已移除', !s.footerText, String(s.footerText))
      hit('W0d 页面上没有「保存」按钮（全部即存）', s.saveBtns === 0, String(s.saveBtns))
      hit(
        'W1 账号面板有「添加账号」，列表里有种子账号 demoUser',
        s.addBtn && s.rows.some((r) => r.name === 'demoUser'),
        JSON.stringify(s.rows.map((r) => r.name))
      )
      hit(
        'W2 账号面板没有密码输入框、也没有任何勾选框（只读勾选已删）',
        s.pwInputs === 0 && s.checkCount === 0,
        JSON.stringify({ pwInputs: s.pwInputs, checkCount: s.checkCount })
      )
      // 种子账号 demoUser 的权限里有兼容别名 web-manage：界面不展示「管理」胶囊
      const manageCaps = await page.evaluate(
        () => document.querySelectorAll('[data-settings-group="dav-users"] button[title="网页管理"]').length
      )
      hit('W2b 账号列表与弹窗都没有「管理」胶囊（兼容别名不展示）', manageCaps === 0, String(manageCaps))

      // 添加：名称 / 密码 / 手输根文件夹 / 只带「读」的权限
      await openAdd()
      s = await waitFor(snap, (x) => x.titles.includes('添加账号'), '添加对话框打开')
      hit('W3 点「添加账号」弹出对话框', s.titles.length === 1, JSON.stringify(s.titles))
      await fillModal({
        name: alice,
        password: 'pw-123456',
        root: '/相册/测试',
        perms: { read: true, write: false, overwrite: false, delete: false },
      })
      await modalButton('保存')
      s = await waitFor(snap, (x) => !x.titles.length && x.rows.some((r) => r.name === alice), '保存后列表出现该行')
      const createdReq = lastWrite()
      hit(
        'W4 保存成功：对话框关闭、列表出现该行',
        !s.titles.length && s.rows.some((r) => r.name === alice) && !s.emptyHint,
        JSON.stringify(s.rows.map((r) => r.name))
      )
      hit(
        'W4b 创建请求体：permissions 只带授予的「读」',
        createdReq?.method === 'POST' &&
          createdReq?.body?.name === alice &&
          JSON.stringify(createdReq?.body?.permissions) === JSON.stringify(['read']),
        JSON.stringify(createdReq?.body ?? null)
      )
      hit(
        'W5 行内容：根文件夹路径、读胶囊已授予而写胶囊未授予',
        s.cardText.includes('/相册/测试') &&
          capsOfRow(s, alice)?.['read'] === true &&
          capsOfRow(s, alice)?.['write'] === false,
        JSON.stringify(capsOfRow(s, alice))
      )

      // 编辑：预填 + 密码已设对勾；「选择」叠开选择器；Esc 只关选择器
      await rowButton(alice, '编辑')
      s = await waitFor(snap, (x) => x.titles.includes('编辑账号'), '编辑对话框打开')
      const prefill = await page.evaluate((capTitles) => {
        const modals = [...document.querySelectorAll('div.z-\\[70\\]')]
        const m = modals[modals.length - 1]
        const texts = [...m.querySelectorAll('input[type="text"]')]
        const caps = {}
        for (const t of capTitles) {
          const btn = [...m.querySelectorAll('button[data-perm]')].find((b) => b.dataset.perm === t)
          caps[t] = btn ? !!btn.querySelector('svg') : null
        }
        return {
          name: texts[0]?.value ?? null,
          root: texts[1]?.value ?? null,
          check: !!m.querySelector('div.relative > svg'),
          caps,
        }
      }, CAPS)
      hit(
        'W6 编辑对话框：名称与根文件夹预填、读胶囊已授予、密码已设对勾',
        s.titles.includes('编辑账号') &&
          prefill.name === alice &&
          prefill.root === '/相册/测试' &&
          prefill.caps['read'] === true &&
          prefill.check,
        JSON.stringify({ titles: s.titles, ...prefill })
      )
      await modalButton('选择')
      s = await waitFor(snap, (x) => x.titles.includes('选择云端文件夹') && x.titles.includes('编辑账号'), '选择器叠开')
      hit(
        'W7 「选择」叠开选择器：两层同时可见',
        s.titles.join('|') === '编辑账号|选择云端文件夹',
        JSON.stringify(s.titles)
      )
      await page.screenshot({ path: tmpShot('webdav-user-picker.png') })
      await page.keyboard.press('Escape')
      s = await waitFor(
        snap,
        (x) => !x.titles.includes('选择云端文件夹') && x.titles.includes('编辑账号'),
        'Esc 关选择器'
      )
      hit(
        'W8 Esc 只关选择器：编辑对话框还在',
        s.titles.length === 1 && s.titles[0] === '编辑账号',
        JSON.stringify(s.titles)
      )

      // 对话框里勾「删除」：隐含链 删除 ⇒ 覆盖改 ⇒ 写 ⇒ 读，三个前置自动带上
      await fillModal({ name: null, password: null, root: null, perms: { delete: true } })
      const dlgCaps = await modalCaps()
      hit(
        'W9 对话框里勾「删除」：「覆盖改」「写」「读」（隐含项）自动带上',
        dlgCaps['delete'] === true &&
          dlgCaps['overwrite'] === true &&
          dlgCaps['write'] === true &&
          dlgCaps['read'] === true,
        JSON.stringify(dlgCaps)
      )
      // 对话框里关「写」：「覆盖改」「删除」连带关掉，「读」保持
      await fillModal({ name: null, password: null, root: null, perms: { write: false } })
      const dlgCapsOff = await modalCaps()
      hit(
        'W9a 对话框里关「写」：「覆盖改」「删除」连带关、「读」保持',
        dlgCapsOff['write'] === false &&
          dlgCapsOff['overwrite'] === false &&
          dlgCapsOff['delete'] === false &&
          dlgCapsOff['read'] === true,
        JSON.stringify(dlgCapsOff)
      )
      await modalButton('保存')
      s = await waitFor(snap, (x) => !x.titles.length && capsOfRow(x, alice)?.['read'] === true, 'W9 保存后回填')
      const put9 = lastWrite()
      hit(
        'W9b 保存的更新：permissions 是对话框的全量集合（只剩「读」），后端回填后界面一致',
        put9?.method === 'POST' &&
          put9?.body?.permissions?.join() === 'read' &&
          capsOfRow(s, alice)?.['read'] === true &&
          capsOfRow(s, alice)?.['write'] === false,
        JSON.stringify({ put: put9?.body ?? null, caps: capsOfRow(s, alice) })
      )

      // 负向一：重名（大小写变体）被拒
      const rowsBefore = s.rows.length
      await openAdd()
      await waitFor(snap, (x) => x.titles.includes('添加账号'), '重开添加对话框')
      const variant = alice.toUpperCase()
      await fillModal({ name: variant, password: 'pw-123456', root: '/', perms: { read: true } })
      await modalButton('保存')
      await page.waitForFunction(() => document.body.innerText.includes('用户名已存在'), { timeout: 5000 })
      s = await snap()
      hit(
        'W10 重名（大小写变体）被拒：对话框没关、行数不变',
        s.titles.includes('添加账号') && s.rows.length === rowsBefore && !s.rows.some((r) => r.name === variant),
        JSON.stringify({ titles: s.titles, rows: s.rows.map((r) => r.name) })
      )

      // 负向二：密码为空被拒（前端不拦，POST 真的发出去、被后端 400 拒绝）
      const postsBefore11 = accountResponses.filter((r) => r.method === 'POST').length
      await fillModal({ name: bob, password: '', root: '/文档', perms: { read: true } })
      await modalButton('保存')
      const post11 = await waitFor(
        () => accountResponses.filter((r) => r.method === 'POST'),
        (rs) => rs.length > postsBefore11 && rs[rs.length - 1].status === 400,
        '空密码的 POST 被 400 拒绝'
      )
      const post11Req = lastWrite()
      s = await snap()
      hit(
        'W11 密码为空被拒：POST（password 为空）收到 400、对话框没关、行数不变',
        post11[post11.length - 1].status === 400 &&
          post11Req?.method === 'POST' &&
          post11Req?.body?.name === bob &&
          post11Req?.body?.password === '' &&
          s.titles.includes('添加账号') &&
          s.rows.length === rowsBefore &&
          !s.rows.some((r) => r.name === bob),
        JSON.stringify({
          post: post11[post11.length - 1],
          body: post11Req?.body ?? null,
          titles: s.titles,
          rows: s.rows.map((r) => r.name),
        })
      )
      await modalButton('取消')
      s = await waitFor(snap, (x) => !x.titles.length, '关掉添加对话框')

      // 新建第二个账号（读 + 写 + 网页），随后做行内胶囊断言、再删除它
      await openAdd()
      await waitFor(snap, (x) => x.titles.includes('添加账号'), '再开添加对话框')
      await fillModal({
        name: bob,
        password: 'pw-654321',
        root: '/文档',
        perms: { read: true, write: true, overwrite: false, delete: false },
      })
      await modalButton('保存')
      s = await waitFor(snap, (x) => !x.titles.length && x.rows.some((r) => r.name === bob), '第二个账号出现')
      hit(
        'W12 新建第二个账号（读+写）成功',
        !s.titles.length && s.rows.length === rowsBefore + 1 && s.rows.some((r) => r.name === bob),
        JSON.stringify(s.rows.map((r) => r.name))
      )

      // —— 行内即存的四级隐含链联动（每步等回填落定再点下一颗）——
      await rowCapsule(bob, 'overwrite')
      s = await waitFor(
        snap,
        (x) => capsOfRow(x, bob)?.['overwrite'] === true && busyOfRow(x, bob) === false,
        '行内开「覆盖改」并回填'
      )
      const putB = lastWrite()
      hit(
        'W12b 行内点「覆盖改」即存：body 带 overwrite，回填后「写」仍勾',
        putB?.method === 'POST' &&
          putB?.body?.permissions?.join() === 'read,write,overwrite' &&
          capsOfRow(s, bob)?.['write'] === true,
        JSON.stringify({ put: putB?.body ?? null, caps: capsOfRow(s, bob) })
      )

      await rowCapsule(bob, 'write')
      s = await waitFor(
        snap,
        (x) => capsOfRow(x, bob)?.['write'] === false && busyOfRow(x, bob) === false,
        '行内关「写」并回填'
      )
      const putC = lastWrite()
      hit(
        'W12c 行内关「写」：「覆盖改」连带关、「读」保持，body 只剩 read',
        putC?.body?.permissions?.join() === 'read' &&
          capsOfRow(s, bob)?.['overwrite'] === false &&
          capsOfRow(s, bob)?.['read'] === true,
        JSON.stringify({ put: putC?.body ?? null, caps: capsOfRow(s, bob) })
      )

      await rowCapsule(bob, 'delete')
      s = await waitFor(
        snap,
        (x) => capsOfRow(x, bob)?.['delete'] === true && busyOfRow(x, bob) === false,
        '行内开「删除」并回填'
      )
      const putD = lastWrite()
      hit(
        'W12d 行内开「删除」：写与覆盖改保持勾选，body 全集',
        putD?.method === 'POST' &&
          putD?.body?.permissions?.join() === 'read,write,overwrite,delete' &&
          capsOfRow(s, bob)?.['overwrite'] === true &&
          capsOfRow(s, bob)?.['write'] === true,
        JSON.stringify({ put: putD?.body ?? null, caps: capsOfRow(s, bob) })
      )

      await rowCapsule(bob, 'write')
      s = await waitFor(
        snap,
        (x) => capsOfRow(x, bob)?.['write'] === false && busyOfRow(x, bob) === false,
        '行内再关「写」并回填'
      )
      const putE = lastWrite()
      hit(
        'W12e 行内关「写」：「覆盖改」「删除」连带关、「读」保持，body 只剩 read',
        putE?.body?.permissions?.join() === 'read' &&
          capsOfRow(s, bob)?.['delete'] === false &&
          capsOfRow(s, bob)?.['overwrite'] === false &&
          capsOfRow(s, bob)?.['read'] === true,
        JSON.stringify({ put: putE?.body ?? null, caps: capsOfRow(s, bob) })
      )

      await rowCapsule(bob, 'write')
      s = await waitFor(
        snap,
        (x) => capsOfRow(x, bob)?.['write'] === true && busyOfRow(x, bob) === false,
        '行内开「写」并回填'
      )
      const putF = lastWrite()
      hit(
        'W12f 行内开「写」：body = read,write',
        putF?.body?.permissions?.join() === 'read,write',
        JSON.stringify({ put: putF?.body ?? null })
      )

      await rowButton(bob, '删除')
      await waitFor(snap, (x) => x.titles.includes('删除账号'), '删除确认框打开')
      const cs = await confirmSnap()
      hit(
        'W13 确认框文案：标题、正文（复述标题的补充说明已随文案精简删除，不再渲染）',
        cs.title === '删除账号' && cs.ps.length === 1 && cs.ps[0] === `删除账号「${bob}」？`,
        JSON.stringify(cs)
      )
      await page.screenshot({ path: tmpShot('webdav-user-confirm.png') })
      await modalButton('删除')
      s = await waitFor(snap, (x) => !x.titles.length && !x.rows.some((r) => r.name === bob), '删除完成')
      hit(
        'W14 确认后行消失，其余行不受影响',
        !s.rows.some((r) => r.name === bob) && s.rows.some((r) => r.name === alice),
        JSON.stringify(s.rows.map((r) => r.name))
      )

      // 取消删除：行还在
      await rowButton(alice, '删除')
      await waitFor(snap, (x) => x.titles.includes('删除账号'), '删除确认框再开')
      await page.keyboard.press('Escape')
      s = await waitFor(snap, (x) => !x.titles.length, '确认框取消')
      hit(
        'W15 取消删除：行还在',
        !s.titles.length && s.rows.some((r) => r.name === alice),
        JSON.stringify(s.rows.map((r) => r.name))
      )

      // 护栏：面板里不应再有端口输入框与「公网访问」勾选（两道开关已合成一道）
      s = await snap()
      hit(
        'W16 WebDAV 与账号面板都没有端口输入框（type=number）与「公网访问」勾选',
        s.numberInputs === 0 && !s.publicCheck,
        JSON.stringify({ numberInputs: s.numberInputs, publicCheck: s.publicCheck })
      )
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('webdav-user-error.png') }).catch(() => {})
    } finally {
      await cleanup()
    }

    // 接口级护栏（跑在 mock 的内存态上；400 的控制台噪音已由 ignore4xx 过滤）。
    // 四级统一后「没有 WebDAV 账号」不可经接口制造（凡有任一权限即可登 WebDAV、且接口不允许空权限），
    // 改为断言这几条不变量本身：权限按契约顺序输出；空权限账号被拒；有账号时可开启。
    let webdav0 = null
    let accounts0 = null
    try {
      const snapshot = await page.evaluate(async () => {
        const st = await fetch('/api/system/webdav').then((r) => r.json())
        const accs = await fetch('/api/system/accounts').then((r) => r.json())
        return {
          enabled: !!st.enabled,
          webdavKeys: Object.keys(st).sort(),
          accounts: (accs.accounts ?? []).map((a) => ({ id: a.id, permissions: a.permissions })),
        }
      })
      webdav0 = snapshot.enabled
      accounts0 = snapshot.accounts
      hit(
        'W19a 设置接口形状：GET /api/system/webdav 只有 enabled，账号列表里都有 permissions',
        snapshot.webdavKeys.join() === 'enabled' &&
          snapshot.accounts.length > 0 &&
          snapshot.accounts.every((a) => Array.isArray(a.permissions)),
        JSON.stringify({ webdavKeys: snapshot.webdavKeys, n: snapshot.accounts.length })
      )

      const guard = `wdtest-g-${suffix}`
      const made = await page.evaluate(async (u) => {
        const res = await fetch('/api/system/accounts', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            name: u,
            password: 'pw-31337',
            root: '/',
            permissions: ['read', 'write', 'overwrite', 'delete'],
          }),
        })
        return { status: res.status, body: await res.json().catch(() => null) }
      }, guard)
      if (made.status !== 200 || !made.body?.id) throw new Error(`建测试账号失败：${JSON.stringify(made)}`)
      hit(
        'W20a 账号响应形状：permissions 按契约顺序输出（四级）',
        JSON.stringify(made.body.permissions) === JSON.stringify(['read', 'write', 'overwrite', 'delete']),
        JSON.stringify(made.body)
      )

      const on = await page.evaluate(async () => {
        const res = await fetch('/api/system/webdav', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ enabled: true }),
        })
        return { status: res.status, body: await res.json().catch(() => null) }
      })
      hit(
        'W20 有账号时开启成功：enabled=true、响应只有 enabled 字段',
        on.status === 200 && on.body?.enabled === true && Object.keys(on.body).sort().join() === 'enabled',
        JSON.stringify(on.body)
      )

      const empty = await page.evaluate(async () => {
        const res = await fetch('/api/system/accounts', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            name: `wdtest-e-${Math.random().toString(36).slice(2, 8)}`,
            password: 'pw',
            root: '/',
            permissions: [],
          }),
        })
        return { status: res.status, body: await res.json().catch(() => null) }
      })
      hit(
        'W21 不存在「无权限账号」：创建空权限账号被 400 拒绝',
        empty.status === 400,
        `${empty.status} ${empty.body?.message ?? ''}`
      )
    } catch (e) {
      hit('接口级护栏执行中断', false, String(e).slice(0, 300))
    } finally {
      // 恢复顺序：还原全部账号权限 → 按前缀删测试账号 → 恢复 enabled
      if (accounts0) {
        await page
          .evaluate(async (list) => {
            for (const a of list) {
              await fetch('/api/system/accounts/update', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ id: a.id, permissions: a.permissions }),
              }).catch(() => {})
            }
          }, accounts0)
          .catch(() => {})
      }
      await cleanup()
      if (webdav0 !== null) {
        await page
          .evaluate(async (enabled) => {
            await fetch('/api/system/webdav', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ enabled }),
            })
          }, webdav0)
          .catch(() => {})
      }
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第八节：远程访问设置（SettingsView 远程访问卡） ----------
// 把页面请求里的 /api/system/remote 拦截成按契约应答的假后端，其余请求照常走 vite 代理。
// 不直接用真 mock 的原因：password_set 一旦置位无法经契约接口清除，连跑两遍时「无密码启用
// 被拒」会失真；假后端随隐身上下文销毁，状态不残留（mock 实现本身另有手工核对）。
// 浏览器的原生认证弹窗不在验证范围（假后端不返回 401）。

// 假后端的白名单校验（照契约）：IPv4 四段式 / 含冒号的 IPv6 形态 + CIDR 掩码按地址族限范围
function validIpOrCidrText(raw) {
  const s = String(raw ?? '').trim()
  if (!s) return false
  const slash = s.indexOf('/')
  if (slash !== s.lastIndexOf('/')) return false
  const ip = slash === -1 ? s : s.slice(0, slash)
  const v4 = /^(?:\d{1,3})(?:\.\d{1,3}){3}$/.test(ip) && ip.split('.').every((n) => Number(n) <= 255)
  const v6 = /^[0-9a-fA-F:]+$/.test(ip) && ip.includes(':')
  if (!v4 && !v6) return false
  if (slash === -1) return true
  const maskText = s.slice(slash + 1)
  if (!/^\d+$/.test(maskText)) return false
  const mask = Number(maskText)
  return v4 ? mask <= 32 : mask <= 128
}

// 假后端的域名校验（照契约）：合法主机名（字母 / 数字 / - / .，无 scheme、路径、端口）
function validHostText(raw) {
  const s = String(raw ?? '')
    .trim()
    .toLowerCase()
  if (!s || s.length > 253) return false
  return /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*$/.test(s)
}

// 假远程后端：GET / POST /api/system/remote，校验不通过 400 且状态不变（照契约，开启时
// 先查密码、再查白名单至少一项）。返回 puts（每次 POST 的请求体）供断言。
function installFakeRemote(page) {
  const state = { enabled: false, allowed_ips: [], allowed_hosts: [], password_set: false }
  const puts = []
  page.setRequestInterception(true)
  page.on('request', (req) => {
    const url = new URL(req.url())
    if (url.pathname !== '/api/system/remote') return req.continue()
    const reply = (status, body) => req.respond({ status, contentType: 'application/json', body: JSON.stringify(body) })
    if (req.method() === 'GET') return setTimeout(() => reply(200, state), 60)
    if (req.method() !== 'POST') return reply(405, { code: 405, message: '方法不允许' })
    let body
    try {
      body = JSON.parse(req.postData() ?? '{}')
    } catch {
      return reply(400, { code: 400, message: '请求体无效' })
    }
    puts.push(body)
    if (!Array.isArray(body.allowed_ips)) return reply(400, { code: 400, message: '白名单 IP 无效' })
    if (body.allowed_ips.length > 64) return reply(400, { code: 400, message: '白名单 IP 最多 64 项' })
    const ips = body.allowed_ips.map((s) => String(s).trim()).filter(Boolean)
    for (const it of ips) {
      if (!validIpOrCidrText(it)) return reply(400, { code: 400, message: `白名单 IP 含无效项：${it}` })
    }
    if (!Array.isArray(body.allowed_hosts)) return reply(400, { code: 400, message: '白名单域名无效' })
    if (body.allowed_hosts.length > 64) return reply(400, { code: 400, message: '白名单域名最多 64 项' })
    const hosts = body.allowed_hosts.map((s) => String(s).trim().toLowerCase()).filter(Boolean)
    for (const it of hosts) {
      if (!validHostText(it)) return reply(400, { code: 400, message: `白名单域名含无效项：${it}` })
    }
    const hasPassword = state.password_set || (typeof body.password === 'string' && body.password !== '')
    if (body.enabled && !hasPassword) {
      return reply(400, { code: 400, message: '允许远程连接需要先设置密码' })
    }
    if (body.enabled && !ips.length && !hosts.length) {
      return reply(400, { code: 400, message: '允许远程连接需要至少一项 IP 或域名白名单，否则所有连接都会被重置' })
    }
    state.enabled = Boolean(body.enabled)
    state.allowed_ips = ips
    state.allowed_hosts = hosts
    if (typeof body.password === 'string' && body.password) state.password_set = true
    return reply(200, state)
  })
  return { state, puts }
}

async function remoteSection(browser, check, errors) {
  console.log('—— 回归：远程访问设置 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '远程访问', hit, errors, { ignore4xx: true })
    const fake = installFakeRemote(page)

    // 「网络」面板（data-settings-group="network"）快照。
    // 白名单读新编辑器（data-whitelist）里的表行（data-type / data-value）；错误框按
    // .text-error 找（编辑器里 hover:text-error 是完整 token，不会被误匹配）。
    const panelOf = () =>
      page.evaluate(() => {
        const net = document.querySelector('[data-settings-group="network"]')
        if (!net) return null
        const wl = net.querySelector('[data-whitelist]')
        return {
          enabled: net.querySelector('input[type="checkbox"]')?.checked ?? null,
          busy: net.querySelector('input[type="checkbox"]')?.disabled ?? null,
          radios: net.querySelectorAll('input[type="radio"]').length,
          hasWhitelist: !!wl,
          rows: wl
            ? [...wl.querySelectorAll('[data-whitelist-row]')].map((el) => ({
                type: el.getAttribute('data-type'),
                value: el.getAttribute('data-value'),
              }))
            : null,
          addDisabled: wl?.querySelector('[data-whitelist-add]')?.disabled ?? null,
          hasClear: !!wl?.querySelector('[data-whitelist-clear]'),
          inputValue: wl?.querySelector('[data-whitelist-input]')?.value ?? null,
          check: !!net.querySelector('div.relative > svg'),
          errorText: net.querySelector('.text-error')?.textContent.trim() ?? '',
          saveBtns: [...document.querySelectorAll('button')].filter(
            (b) => !b.closest('div.z-\\[70\\]') && b.textContent.replace(/\s+/g, '').trim() === '保存'
          ).length,
          plainWarn: net.textContent.includes('公网访问为明文 HTTP'),
          proxyHint: net.textContent.includes('反向代理 / 穿透须透传 Host'),
        }
      })

    // 网络面板的「允许远程连接」开关（即存：点击即发 PUT）
    async function toggleEnabled() {
      await page.evaluate(() => {
        const net = document.querySelector('[data-settings-group="network"]')
        net.querySelector('input[type="checkbox"]').click()
      })
    }

    // 等在途 PUT 结束：保存期间整卡禁用（开关与白名单编辑器共用同一个 saving 状态）
    const waitIdle = () => waitFor(panelOf, (c) => c.busy === false, '保存完成（开关恢复可点）')

    // 白名单添加栏：点入焦点后真实键入；commit=false 只键入不提交（测清除 × / 「添加」按钮）
    async function whitelistType(text, { commit = true } = {}) {
      await waitIdle()
      await page.click('[data-whitelist-input]')
      await page.keyboard.type(text)
      if (commit) await page.keyboard.press('Enter')
    }

    // 多行 / 逗号分隔文本：模拟一次真实粘贴（编辑器在 paste 事件里拦住整批拆分）。
    // 注意 input.value 赋值会被浏览器剥掉换行，多行文本必须走 paste 路径。
    async function whitelistPaste(text) {
      await waitIdle()
      await page.evaluate((t) => {
        const input = document.querySelector('[data-whitelist-input]')
        const dt = new DataTransfer()
        dt.setData('text/plain', t)
        input.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }))
      }, text)
    }

    // 点指定表行的删除 ×（走编辑器的真实交互）
    async function removeRow(value) {
      await waitIdle()
      await page.evaluate((v) => {
        const row = document.querySelector(`[data-whitelist] [data-whitelist-row][data-value="${v}"]`)
        if (!row) throw new Error(`找不到表行：${v}`)
        row.querySelector('[data-whitelist-remove]').click()
      }, value)
    }

    // 点指定表行行首的类型小字（IP ⇄ 域名切换，走编辑器的真实交互）
    async function switchType(value) {
      await waitIdle()
      await page.evaluate((v) => {
        const row = document.querySelector(`[data-whitelist] [data-whitelist-row][data-value="${v}"]`)
        if (!row) throw new Error(`找不到表行：${v}`)
        row.querySelector('[data-whitelist-type]').click()
      }, value)
    }

    // 等面板里出现指定文案（错误框 / 提醒条）
    const waitPanelText = (text) =>
      page
        .waitForFunction(
          (t) => {
            const net = document.querySelector('[data-settings-group="network"]')
            return net?.textContent.includes(t) ?? false
          },
          { timeout: 5000 },
          text
        )
        .then(() => true)

    // 假后端当前状态（页面上下文里 fetch，走拦截）
    const backendState = () => page.evaluate(() => fetch('/api/system/remote').then((r) => r.json()))

    // 等最后一次即存 PUT 的请求体满足条件再断言它：UI 更新是同步的（v-model 一改就渲染），
    // 请求记录要过一道 CDP 拦截器，「看到 UI 变了就读 fake.puts」会读到上一次的请求体。
    const waitLastPut = (pred, label) =>
      waitFor(
        async () => ({ n: fake.puts.length }),
        () => fake.puts.length > 0 && pred(fake.puts[fake.puts.length - 1]),
        label
      )

    // 等指定序号的 PUT 到达并满足条件：断言按序号取请求体，不依赖「最后一次请求」
    const waitPutAt = (idx, pred, label) =>
      waitFor(
        async () => ({ n: fake.puts.length }),
        () => fake.puts.length > idx && pred(fake.puts[idx]),
        label
      )

    // 进设置页（可从其它视图切回来复用：设置页重挂载会重新拉取）
    const openSettings = async (hint) => {
      await page.evaluate(() => {
        const btn = document.querySelector('aside nav button[title="设置"]')
        if (!btn) throw new Error('找不到侧栏入口：设置')
        btn.click()
      })
      await waitFor(panelOf, (c) => c && c.enabled !== null, hint)
    }

    // 切走再切回设置页：设置页重新挂载、重新拉取
    const reopenSettings = async () => {
      await page.evaluate(() => {
        const btn = document.querySelector('aside nav button[title="个人云"]')
        if (!btn) throw new Error('找不到侧栏入口：个人云')
        btn.click()
      })
      await sleep(300)
      await openSettings('重进设置页')
    }

    try {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await openSettings('网络面板出现')
      const c1 = await panelOf()
      hit(
        'R1 网络面板初始形态：开关关、白名单一块表（没有 [data-whitelist-row]）、空输入「添加」禁用且无清除 ×、密码框无对勾、无明文提醒、无保存按钮、没有监听单选',
        c1.enabled === false &&
          c1.radios === 0 &&
          c1.hasWhitelist === true &&
          c1.rows.length === 0 &&
          c1.addDisabled === true &&
          c1.hasClear === false &&
          !c1.check &&
          !c1.plainWarn &&
          !c1.proxyHint &&
          c1.saveBtns === 0,
        JSON.stringify(c1)
      )

      // 勾「允许远程连接」即存：没有密码（契约先查密码），被拒 → 面板内错误框 + 开关回弹
      await toggleEnabled()
      await waitPanelText('允许远程连接需要先设置密码')
      const b2 = await waitFor(panelOf, (c) => c.enabled === false, '开关回弹')
      const st2 = await backendState()
      hit(
        'R2 无密码启用被拒（即存）：错误显示在面板里、开关回弹、后端 enabled 仍为 false、请求体 enabled=true 且不带 listen',
        b2.enabled === false &&
          b2.errorText.includes('允许远程连接需要先设置密码') &&
          st2.enabled === false &&
          fake.puts.length === 1 &&
          fake.puts[0].enabled === true &&
          Array.isArray(fake.puts[0].allowed_ips) &&
          Array.isArray(fake.puts[0].allowed_hosts) &&
          !('listen' in fake.puts[0]),
        JSON.stringify({ st: st2, put: fake.puts[0], ui: b2 })
      )

      // 键入密码回车提交（失焦与回车同走 change）：即存成功、对勾出现
      await page.focus('[data-settings-group="network"] input[type="password"]')
      await page.keyboard.type('pw-123456')
      await page.keyboard.press('Enter')
      const b3 = await waitFor(panelOf, (c) => c.check, '密码对勾出现')
      const st3 = await backendState()
      hit(
        'R3 密码回车提交即存：password_set=true、对勾出现、请求体带 password 字段',
        b3.check && st3.password_set === true && fake.puts[1]?.password === 'pw-123456',
        JSON.stringify({ st: st3, put: fake.puts[1] })
      )

      // 白名单添加栏键入域名 + 回车提交（输入 + 回车添加）：即存成功，host 行出现
      await whitelistType('cirrus.example.com')
      await waitLastPut((p) => p.allowed_hosts.join() === 'cirrus.example.com', '域名的即存 PUT 到达')
      const r4 = await waitFor(panelOf, (c) => c.rows.length === 1, '域名行出现')
      const st4 = await backendState()
      hit(
        'R4 输入 + 回车添加域名（自动判型进 allowed_hosts）：行 data-type=host、后端与行一致、请求体是数组、到此恰好三笔 PUT',
        r4.rows.length === 1 &&
          r4.rows[0].type === 'host' &&
          r4.rows[0].value === 'cirrus.example.com' &&
          st4.allowed_hosts.join() === 'cirrus.example.com' &&
          st4.allowed_ips.length === 0 &&
          fake.puts.length === 3 &&
          Array.isArray(fake.puts[2].allowed_hosts),
        JSON.stringify({ st: st4, put: fake.puts[2], ui: r4.rows })
      )

      // 勾「允许远程连接」即存：开启成功，明文 HTTP 提醒出现
      await toggleEnabled()
      const b5 = await waitFor(panelOf, (c) => c.plainWarn, '明文提醒出现')
      const st5 = await backendState()
      hit(
        'R5 启用成功（即存）：enabled=true、明文 HTTP 提醒',
        st5.enabled === true && b5.plainWarn,
        JSON.stringify({ st: st5 })
      )

      // 白名单键入非法 IP：形状像 IP（四段数字）→ 判型归 IP、进 allowed_ips，被假后端拒绝
      await whitelistType('999.1.1.1')
      await waitPanelText('白名单 IP 含无效项')
      const b6 = await waitFor(panelOf, (c) => c.rows.length === 1, '非法 IP 行回弹')
      const st6 = await backendState()
      hit(
        'R6 非法 IP 被拒（999.1.1.1 判型归 IP）：错误显示在面板里、行回弹只剩域名行、后端白名单 IP 仍为空',
        b6.rows.length === 1 &&
          b6.rows[0].type === 'host' &&
          b6.errorText.includes('白名单 IP 含无效项') &&
          st6.allowed_ips.length === 0,
        JSON.stringify({ st: st6, ui: b6 })
      )

      // 删除 × 删掉唯一的域名行（保持启用）：空白名单被拒，行回弹、后端不变
      await removeRow('cirrus.example.com')
      await waitPanelText('允许远程连接需要至少一项 IP 或域名白名单')
      const st7 = await backendState()
      const r7 = await waitFor(panelOf, (c) => c.rows.length === 1, '域名行回弹')
      hit(
        'R7 删除 × 删唯一域名（启用中被拒）：错误显示在面板里、行回弹、后端域名白名单不变',
        r7.rows.length === 1 &&
          r7.rows[0].value === 'cirrus.example.com' &&
          st7.enabled === true &&
          st7.allowed_hosts.join() === 'cirrus.example.com',
        JSON.stringify({ st: st7, ui: r7.rows })
      )

      // 「添加」按钮提交：键入合法 IP 不回车（清除 × 出现、按钮可点）→ 点按钮即存
      await whitelistType('203.0.113.7', { commit: false })
      const r8pre = await panelOf()
      await page.click('[data-whitelist-add]')
      await waitLastPut((p) => p.allowed_ips.join() === '203.0.113.7', '「添加」按钮的即存 PUT 到达')
      const r8 = await waitFor(
        panelOf,
        (c) => c.rows.some((r) => r.type === 'ip' && r.value === '203.0.113.7'),
        'IP 行出现'
      )
      const st8 = await backendState()
      hit(
        'R8 「添加」按钮提交合法 IP：键入期间清除 × 出现、按钮可点；提交后行（data-type=ip）与请求体一致，域名行保留',
        r8pre.hasClear === true &&
          r8pre.addDisabled === false &&
          st8.allowed_ips.join() === '203.0.113.7' &&
          r8.rows.some((r) => r.type === 'ip' && r.value === '203.0.113.7') &&
          r8.rows.some((r) => r.type === 'host' && r.value === 'cirrus.example.com'),
        JSON.stringify({ st: st8, put: fake.puts[fake.puts.length - 1], ui: r8.rows, pre: r8pre })
      )

      // 取消启用：即存成功，明文提醒消失；重进设置页开关保持关闭
      await toggleEnabled()
      const b9 = await waitFor(panelOf, (c) => c && !c.plainWarn && !c.enabled, '关闭成功提醒消失')
      const st9 = await backendState()
      await reopenSettings()
      const c9 = await panelOf()
      hit(
        'R9 关闭远程访问（即存）：enabled=false、明文提醒消失、重进设置页后开关仍为关',
        st9.enabled === false && !b9.plainWarn && c9.enabled === false,
        JSON.stringify({ st: st9, after: { enabled: c9.enabled } })
      )

      // —— 白名单编辑器的行为（此时 enabled=false，即存的 PUT 不吃密码 / 白名单校验）——

      // 清除 ×：键入不提交 → 点清除 → 输入框清空、「添加」回到禁用、清除 × 消失、没有发出请求
      const putsBefore10 = fake.puts.length
      await whitelistType('198.51.100.9', { commit: false })
      const r10pre = await panelOf()
      await page.click('[data-whitelist-clear]')
      await waitIdle()
      const r10 = await panelOf()
      hit(
        'R10 清除 ×：键入后出现、点了清空输入框并保持「添加」禁用、不发请求、表行不变',
        r10pre.hasClear === true &&
          r10pre.addDisabled === false &&
          r10.inputValue === '' &&
          r10.addDisabled === true &&
          r10.hasClear === false &&
          r10.rows.length === 2 &&
          fake.puts.length === putsBefore10,
        JSON.stringify({ pre: { clear: r10pre.hasClear }, after: r10, puts: fake.puts.length })
      )

      // 多行 / 逗号分隔一次粘四条（IP 与域名混在一起）：自动判型分入两张表，对应一次 PUT
      await whitelistPaste('desk\n203.0.113.52, 10.0.0.0/8\ndesk.example.com')
      await waitLastPut(
        (p) =>
          p.allowed_ips.join() === '203.0.113.7,203.0.113.52,10.0.0.0/8' &&
          p.allowed_hosts.join() === 'cirrus.example.com,desk,desk.example.com',
        '四条的即存 PUT 到达'
      )
      const r11 = await waitFor(panelOf, (c) => c.rows.length === 6, '六行出现')
      const expectedRows = [
        { type: 'ip', value: '203.0.113.7' },
        { type: 'ip', value: '203.0.113.52' },
        { type: 'ip', value: '10.0.0.0/8' },
        { type: 'host', value: 'cirrus.example.com' },
        { type: 'host', value: 'desk' },
        { type: 'host', value: 'desk.example.com' },
      ]
      const put11 = fake.puts[fake.puts.length - 1]
      hit(
        'R11 多行粘贴一次加四条 + 类型自动判定：一条 PUT、先全部 IP 再全部域名、顺序与原文一致',
        JSON.stringify(r11.rows) === JSON.stringify(expectedRows) &&
          Array.isArray(put11.allowed_ips) &&
          Array.isArray(put11.allowed_hosts) &&
          put11.allowed_ips.join() === '203.0.113.7,203.0.113.52,10.0.0.0/8' &&
          put11.allowed_hosts.join() === 'cirrus.example.com,desk,desk.example.com',
        JSON.stringify({ ui: r11.rows, put: put11 })
      )

      // 去重：粘贴的条目与已有条目完全重复 / 只差大小写 → 一条都不加、不发请求
      const putsBefore12 = fake.puts.length
      await whitelistPaste('DESK, 203.0.113.7\n10.0.0.0/8')
      await waitIdle()
      const r12 = await panelOf()
      hit(
        'R12 去重：完全重复与大小写不同都不再加、不发请求、表保持六行',
        r12.rows.length === 6 && fake.puts.length === putsBefore12 && r12.inputValue === '',
        JSON.stringify({ ui: r12.rows, puts: fake.puts.length })
      )

      // 行 × 删除（成功路径）：删 203.0.113.7 → 其余五行保留，后端与表行一致
      await removeRow('203.0.113.7')
      await waitLastPut((p) => p.allowed_ips.join() === '203.0.113.52,10.0.0.0/8', '删除的即存 PUT 到达')
      const r13 = await waitFor(panelOf, (c) => c.rows.length === 5, '行数减一')
      const st13 = await backendState()
      hit(
        'R13 点行尾删除 ×：只删那一条（203.0.113.7），其余保留',
        r13.rows.length === 5 &&
          !r13.rows.some((r) => r.value === '203.0.113.7') &&
          st13.allowed_ips.join() === '203.0.113.52,10.0.0.0/8' &&
          st13.allowed_hosts.length === 3,
        JSON.stringify({ st: st13, ui: r13.rows })
      )

      // 最后一次即存 PUT：请求体里 allowed_ips / allowed_hosts 必须是数组，内容与表行一致、enabled 跟随开关
      await waitLastPut(
        (p) =>
          p.enabled === false &&
          p.allowed_ips.join() === '203.0.113.52,10.0.0.0/8' &&
          p.allowed_hosts.join() === 'cirrus.example.com,desk,desk.example.com',
        '最后一次即存 PUT 到达'
      )
      const lastPut = fake.puts[fake.puts.length - 1]
      hit(
        'R14 即存请求体：allowed_ips / allowed_hosts 是数组、enabled=false、内容与表行一致',
        Array.isArray(lastPut.allowed_ips) &&
          Array.isArray(lastPut.allowed_hosts) &&
          lastPut.enabled === false &&
          lastPut.allowed_ips.join() === '203.0.113.52,10.0.0.0/8' &&
          lastPut.allowed_hosts.join() === 'cirrus.example.com,desk,desk.example.com',
        JSON.stringify(lastPut)
      )

      // 切走再切回设置页：表行回显（先 IP 后域名）与后端状态一致
      await reopenSettings()
      const t15 = await panelOf()
      hit(
        'R15 保存后切走再切回设置页：表行回显与后端状态一致',
        t15.hasWhitelist &&
          JSON.stringify(t15.rows) ===
            JSON.stringify([
              { type: 'ip', value: '203.0.113.52' },
              { type: 'ip', value: '10.0.0.0/8' },
              { type: 'host', value: 'cirrus.example.com' },
              { type: 'host', value: 'desk' },
              { type: 'host', value: 'desk.example.com' },
            ]),
        JSON.stringify(t15)
      )

      // 行首类型小字点按切换 IP ⇄ 域名（纠正自动判型的兜底）：IP 行点类型 → 换到域名表末尾；
      // 再点一次切回 IP 表末尾。断言按序号取 PUT 请求体（waitPutAt），不依赖「最后一次请求」。
      const putsBefore16 = fake.puts.length
      await whitelistType('10.1.2.3')
      await waitPutAt(
        putsBefore16,
        (p) => p.allowed_ips[p.allowed_ips.length - 1] === '10.1.2.3',
        '10.1.2.3 的添加 PUT 到达'
      )
      await waitFor(panelOf, (c) => c.rows.some((r) => r.type === 'ip' && r.value === '10.1.2.3'), 'IP 行出现')
      await switchType('10.1.2.3')
      await waitPutAt(
        putsBefore16 + 1,
        (p) => !p.allowed_ips.includes('10.1.2.3') && p.allowed_hosts[p.allowed_hosts.length - 1] === '10.1.2.3',
        '切到域名表的即存 PUT 到达'
      )
      const r16a = await waitFor(
        panelOf,
        (c) => c.rows.some((r) => r.type === 'host' && r.value === '10.1.2.3'),
        '该行 data-type 变 host'
      )
      const st16a = await backendState()
      await switchType('10.1.2.3')
      await waitPutAt(
        putsBefore16 + 2,
        (p) => p.allowed_ips[p.allowed_ips.length - 1] === '10.1.2.3' && !p.allowed_hosts.includes('10.1.2.3'),
        '切回 IP 表的即存 PUT 到达'
      )
      const r16b = await waitFor(
        panelOf,
        (c) => c.rows.some((r) => r.type === 'ip' && r.value === '10.1.2.3'),
        '该行 data-type 变回 ip'
      )
      const st16b = await backendState()
      hit(
        'R16 点行首类型小字切换 IP ⇄ 域名：IP 行换到域名表末尾（行 data-type=host、PUT 请求体两表各就各位），再点一次切回 IP 表末尾',
        r16a.rows.some((r) => r.type === 'host' && r.value === '10.1.2.3') &&
          !r16a.rows.some((r) => r.type === 'ip' && r.value === '10.1.2.3') &&
          st16a.allowed_ips.join() === '203.0.113.52,10.0.0.0/8' &&
          st16a.allowed_hosts.join() === 'cirrus.example.com,desk,desk.example.com,10.1.2.3' &&
          r16b.rows.some((r) => r.type === 'ip' && r.value === '10.1.2.3') &&
          !r16b.rows.some((r) => r.type === 'host' && r.value === '10.1.2.3') &&
          st16b.allowed_ips.join() === '203.0.113.52,10.0.0.0/8,10.1.2.3' &&
          st16b.allowed_hosts.join() === 'cirrus.example.com,desk,desk.example.com' &&
          fake.puts.length === putsBefore16 + 3,
        JSON.stringify({
          putAdd: fake.puts[putsBefore16],
          putSwitch: fake.puts[putsBefore16 + 1],
          putBack: fake.puts[putsBefore16 + 2],
          a: r16a.rows,
          b: r16b.rows,
        })
      )
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('remote-error.png') }).catch(() => {})
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 排序菜单（两级分组 + 类型键） ----------
// 命令栏「排序」下拉与空白处右键菜单的「排序」子菜单是两级、同构：上组排序键
// （名称 / 修改时间 / 类型 / 大小）四选一、一条分隔线、下组方向（递增 / 递减）二选一，
// 两组各自打勾。点键切键、方向不变；点方向只改方向。两个入口都覆盖（S1~S5 命令栏、
// S6~S9 右键子菜单；后者是「点当前键不翻转」的证人——列头点击仍是有意的翻转，别改）。
// 「类型」按后缀分组排：递增 / 递减只翻转组序（没有后缀的组递增最前、递减最后），
// 同一后缀内恒按名称升序，目录永远排在文件前面。
// 自带一棵小树应答（不碰共用 FS：其他节对 /手机图片 的子目录有精确断言）。
// 导出是为了能单节驱动（改排序 UI 时不必每次全量跑）：另写临时脚本 launch 后只调本节。
export async function sortSection(browser, check, errors) {
  console.log('—— 回归：排序菜单（两级 + 类型） ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '排序', hit, errors)

    const TREE = {
      '/': { dirs: ['类型排序'], files: [] },
      '/类型排序': {
        dirs: ['子目录'],
        files: ['读我.txt', '相册.jpg', '归档.zip', '无后缀', '.gitignore', '备份.txt'],
      },
    }
    page.setRequestInterception(true)
    page.on('request', (req) => {
      const url = new URL(req.url())
      if (url.pathname !== '/api/files/list') return req.continue()
      const p = url.searchParams.get('path') ?? '/'
      const d = TREE[p]
      setTimeout(() => {
        try {
          if (!d)
            return req.respond({
              status: 404,
              contentType: 'application/json',
              body: JSON.stringify({ code: 'not_found', message: '文件不存在' }),
            })
          const items = [
            ...d.dirs.map((name) => ({ name, kind: 'dir', size: 0, modified: '2026-01-01T00:00:00Z' })),
            ...d.files.map((name) => ({ name, kind: 'file', size: 12, modified: '2026-01-01T00:00:00Z' })),
          ]
          req.respond({
            status: 200,
            contentType: 'application/json',
            body: JSON.stringify({ path: p, total: items.length, items }),
          })
        } catch {
          /* 页面已离开，响应无人接 */
        }
      }, 40)
    })

    // 屏上条目顺序（DOM 顺序 = 排序结果）；排序下拉的面板（Teleport 到 body 的玻璃卡，
    // 文件页上唯一含「递增」的面板）
    const order = () =>
      page.evaluate(() => [...document.querySelectorAll('[data-file-item]')].map((e) => e.dataset.fileItem))
    const sortPanel = () =>
      page.evaluate(() => {
        const panel = [...document.querySelectorAll('body > .cirrus-glass-strong.fixed')].find((el) =>
          el.textContent.includes('递增')
        )
        if (!panel) return null
        const rows = [...panel.querySelectorAll('button.menu-item, .menu-divider')]
        const buttons = rows.filter((el) => el.tagName === 'BUTTON')
        return {
          // 行序列：item = 菜单项，divider = 分隔线
          seq: rows.map((el) => (el.tagName === 'BUTTON' ? 'item' : 'divider')).join(),
          labels: buttons.map((el) => el.textContent.trim()),
          // 勾选 = 行内主题色的 Check 图标（未勾的行是占位空白）
          marks: buttons.map((el) => !!el.querySelector('svg.text-primary')),
        }
      })
    const openSortMenu = async () => {
      await page.click('[data-command-row] button[title="排序"]')
      await page.waitForFunction(
        () =>
          [...document.querySelectorAll('body > .cirrus-glass-strong.fixed')].some((el) =>
            el.textContent.includes('递增')
          ),
        { timeout: 5000 }
      )
      await sleep(80)
    }
    const clickMenuItem = async (text) => {
      await page.evaluate((t) => {
        const panel = [...document.querySelectorAll('body > .cirrus-glass-strong.fixed')].find((el) =>
          el.textContent.includes('递增')
        )
        const item = [...panel.querySelectorAll('button.menu-item')].find((b) => b.textContent.trim() === t)
        if (!item) throw new Error(`找不到菜单项：${t}`)
        item.click()
      }, text)
    }

    // 类型排序的期望顺序：目录恒在前；递增 = 无后缀组 → jpg → txt → zip；递减只翻转组序
    //（zip → txt → jpg → 无后缀），组内名称升序一字不动（'备份.txt' 恒在 '读我.txt' 前、
    // '.gitignore' 恒在 '无后缀' 前——后两组正是「方向不翻转组内」的证人）
    const ASC = ['子目录', '.gitignore', '无后缀', '相册.jpg', '备份.txt', '读我.txt', '归档.zip']
    const DESC = ['子目录', '归档.zip', '备份.txt', '读我.txt', '相册.jpg', '.gitignore', '无后缀']

    try {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, { timeout: 30000 })
      // 双击进入 /类型排序
      const box = await (await page.$('[data-file-item="类型排序"]')).boundingBox()
      await dblClickAt(page, box.x + box.width / 2, box.y + box.height / 2)
      await page.waitForFunction(() => !!document.querySelector('[data-file-item="读我.txt"]'), { timeout: 10000 })
      await sleep(150)
      // 默认（名称递增）顺序当基准：S4 的「名称递减」直接用它的镜像断言，不手算拼音序
      const nameAsc = await order()
      hit('S0 进入目录：目录排最前', nameAsc[0] === '子目录', JSON.stringify(nameAsc))

      // S1 下拉两级结构 + 初始勾选（名称 + 递增）
      await openSortMenu()
      const m1 = await sortPanel()
      hit(
        'S1 菜单两级：键四选一在上、分隔线居中、方向二选一在下',
        !!m1 &&
          m1.labels.join() === '名称,修改时间,类型,大小,递增,递减' &&
          m1.seq === 'item,item,item,item,divider,item,item',
        JSON.stringify(m1)
      )
      hit(
        'S1 初始勾选：名称 + 递增',
        !!m1 && m1.marks.join() === 'true,false,false,false,true,false',
        JSON.stringify(m1?.marks)
      )
      await page.screenshot({ path: tmpShot('sort-menu.png') })

      // S2 点「类型」：切键、方向不变（仍递增）
      await clickMenuItem('类型')
      await waitFor(order, (o) => o.join() === ASC.join(), '类型递增的顺序', 5000)
      hit(
        'S2 类型递增：目录在前、无后缀组最前、组内按名称',
        (await order()).join() === ASC.join(),
        JSON.stringify(await order())
      )
      await openSortMenu()
      const m2 = await sortPanel()
      hit(
        'S2 重新打开：类型 + 递增被勾选',
        !!m2 && m2.marks.join() === 'false,false,true,false,true,false',
        JSON.stringify(m2?.marks)
      )

      // S3 点「递减」：只翻转组序，组内名称升序不动
      await clickMenuItem('递减')
      await waitFor(order, (o) => o.join() === DESC.join(), '类型递减的顺序', 5000)
      hit(
        'S3 类型递减：只翻转组序（无后缀组最后）、组内仍按名称、目录仍在前',
        (await order()).join() === DESC.join(),
        JSON.stringify(await order())
      )
      await openSortMenu()
      const m3 = await sortPanel()
      hit(
        'S3 重新打开：类型 + 递减被勾选',
        !!m3 && m3.marks.join() === 'false,false,true,false,false,true',
        JSON.stringify(m3?.marks)
      )

      // S4 点「名称」：切回名称键，方向仍是递减（顺序恰为名称递增的镜像，目录仍在前）
      await clickMenuItem('名称')
      await waitFor(
        order,
        (o) => o[0] === '子目录' && o.slice(1).join() === [...nameAsc.slice(1)].reverse().join(),
        '名称递减的顺序',
        5000
      )
      await openSortMenu()
      const m4 = await sortPanel()
      hit(
        'S4 点键不改方向：名称 + 递减被勾选',
        !!m4 && m4.marks.join() === 'true,false,false,false,false,true',
        JSON.stringify(m4?.marks)
      )

      // S5 点「递增」：只改方向、键不变 → 回到名称递增的原始顺序
      await clickMenuItem('递增')
      await waitFor(order, (o) => o.join() === nameAsc.join(), '名称递增的顺序', 5000)
      await openSortMenu()
      const m5 = await sortPanel()
      hit(
        'S5 点方向不改键：名称 + 递增被勾选',
        !!m5 && m5.marks.join() === 'true,false,false,false,true,false',
        JSON.stringify(m5?.marks)
      )

      // ---------- 右键菜单的「排序」子菜单（与命令栏下拉同构：点键切键方向不变、点方向只改方向） ----------
      // S5 收尾：命令栏下拉还开着（Dropdown 只靠点外面关闭），toggle 一次收掉——
      // 否则它和右键子菜单都被「含递增的玻璃面板」匹配到
      const sortPanelCount = () =>
        page.evaluate(
          () =>
            [...document.querySelectorAll('body > .cirrus-glass-strong.fixed')].filter((el) =>
              el.textContent.includes('递增')
            ).length
        )
      await page.click('[data-command-row] button[title="排序"]')
      await waitFor(sortPanelCount, (n) => n === 0, '命令栏排序下拉收起', 5000)

      // 打开方式：contextmenu 派发到列表容器（FileList 根收 blank-menu → buildBlankMenu），
      // 再对主菜单的「排序」行做真实鼠标悬停（子菜单靠 mouseenter 展开）。子菜单面板与
      // 命令栏下拉同为 body > .cirrus-glass-strong.fixed 且含「递增」，sortPanel / clickMenuItem 原样复用。
      const menuPanels = () => page.evaluate(() => document.querySelectorAll('body > [data-menu-panel]').length)
      const openBlankSortMenu = async () => {
        await page.evaluate(() => {
          const items = [...document.querySelectorAll('[data-file-item]')]
          const last = items[items.length - 1].getBoundingClientRect()
          const holder = document.querySelector('[data-pane-root] .min-h-full')
          holder.dispatchEvent(
            new MouseEvent('contextmenu', {
              bubbles: true,
              cancelable: true,
              clientX: last.x + 24,
              clientY: Math.min(last.bottom + 40, window.innerHeight - 300),
            })
          )
        })
        await page.waitForFunction(() => document.querySelectorAll('body > [data-menu-panel]').length > 0, {
          timeout: 5000,
        })
        await sleep(150) // 等进场过渡结束再量「排序」行的位置
        const row = await page.evaluate(() => {
          const main = [...document.querySelectorAll('body > [data-menu-panel]')].find((el) =>
            [...el.querySelectorAll('button.menu-item')].some((b) => b.textContent.trim() === '排序')
          )
          const r = [...main.querySelectorAll('button.menu-item')]
            .find((b) => b.textContent.trim() === '排序')
            .getBoundingClientRect()
          return { x: r.x + r.width / 2, y: r.y + r.height / 2 }
        })
        await page.mouse.move(row.x, row.y)
        await page.waitForFunction(
          () =>
            [...document.querySelectorAll('body > .cirrus-glass-strong.fixed')].some((el) =>
              el.textContent.includes('递增')
            ),
          { timeout: 5000 }
        )
        await sleep(80)
      }
      // Esc 先关最上层子菜单、再一次收主菜单（ContextMenu 的 keydown 约定）
      const closeMenus = async () => {
        await page.keyboard.press('Escape')
        await sleep(60)
        await page.keyboard.press('Escape')
        await waitFor(menuPanels, (n) => n === 0, '右键菜单收起', 5000)
      }

      // S6 右键子菜单：结构与勾选和当时的状态（名称 + 递增）一致
      await openBlankSortMenu()
      const r6 = await sortPanel()
      hit(
        'S6 右键子菜单两级：键四选一在上、分隔线居中、方向二选一在下',
        !!r6 &&
          r6.labels.join() === '名称,修改时间,类型,大小,递增,递减' &&
          r6.seq === 'item,item,item,item,divider,item,item',
        JSON.stringify(r6)
      )
      hit(
        'S6 右键子菜单勾选与状态一致：名称 + 递增',
        !!r6 && r6.marks.join() === 'true,false,false,false,true,false',
        JSON.stringify(r6?.marks)
      )
      await page.screenshot({ path: tmpShot('sort-blank-menu.png') })
      await closeMenus()

      // S7 点「当前已勾选的键」：不翻转方向——先等菜单关闭（证明点击真的生效，防空转），
      // 再断言顺序与勾选都没变
      await openBlankSortMenu()
      await clickMenuItem('名称')
      await waitFor(menuPanels, (n) => n === 0, '点菜单项后整个菜单关闭', 5000)
      await sleep(150)
      hit(
        'S7 右键点当前键不翻转：屏上顺序不变',
        (await order()).join() === nameAsc.join(),
        JSON.stringify(await order())
      )
      await openBlankSortMenu()
      const r7 = await sortPanel()
      hit(
        'S7 右键点当前键不翻转：勾选仍是名称 + 递增',
        !!r7 && r7.marks.join() === 'true,false,false,false,true,false',
        JSON.stringify(r7?.marks)
      )
      await closeMenus()

      // S8 点「另一个键」：切键、方向保持（仍递增 → 类型递增的顺序）
      await openBlankSortMenu()
      await clickMenuItem('类型')
      await waitFor(order, (o) => o.join() === ASC.join(), '右键切到类型后的顺序', 5000)
      hit('S8 右键切键方向保持：类型递增的顺序', (await order()).join() === ASC.join(), JSON.stringify(await order()))
      await openBlankSortMenu()
      const r8 = await sortPanel()
      hit(
        'S8 右键切键方向保持：类型 + 递增被勾选',
        !!r8 && r8.marks.join() === 'false,false,true,false,true,false',
        JSON.stringify(r8?.marks)
      )
      await closeMenus()

      // S9 点「方向」：只改方向、键不变（类型键不动，组序翻转 → 类型递减的顺序）
      await openBlankSortMenu()
      await clickMenuItem('递减')
      await waitFor(order, (o) => o.join() === DESC.join(), '右键递减后的顺序', 5000)
      hit(
        'S9 右键点方向只改方向：类型递减的顺序',
        (await order()).join() === DESC.join(),
        JSON.stringify(await order())
      )
      await openBlankSortMenu()
      const r9 = await sortPanel()
      hit(
        'S9 右键点方向键不变：类型 + 递减被勾选',
        !!r9 && r9.marks.join() === 'false,false,true,false,false,true',
        JSON.stringify(r9?.marks)
      )
      await closeMenus()
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('sort-error.png') }).catch(() => {})
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第十三节：同步任务运行历史 ----------
// 卡片上的「运行历史」弹窗：mock 返回一条失败运行，检查阶段上下文与逐文件失败明细都在弹窗里。
async function syncHistorySection(browser, check, errors) {
  console.log('—— 回归：同步任务运行历史 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    wireErrors(page, '同步历史', hit, errors)
    await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
    const created = await page.evaluate(async () => {
      const r = await fetch('/api/sync/tasks', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          name: '历史回归',
          direction: 'upload',
          local_dir: 'C:/probe',
          cloud_dir: '/probe',
          recursive: true,
          schedule: { type: 'manual' },
        }),
      })
      return r.ok
    })
    hit('创建同步任务（mock）', created)
    await page.evaluate(() => document.querySelector('aside nav button[title="同步"]')?.click())
    await page.waitForFunction(() => document.querySelectorAll('[data-sync-card]').length > 0, { timeout: 10000 })
    await page.evaluate(() => {
      const card =
        [...document.querySelectorAll('[data-sync-card]')].find((el) => el.textContent.includes('历史回归')) ??
        document.querySelector('[data-sync-card]')
      card?.querySelector('button[title="运行历史"]')?.click()
    })
    await page.waitForFunction(() => !!document.querySelector('[data-sync-run]'), { timeout: 10000 })
    const snap = await page.evaluate(() => ({
      title:
        [...document.querySelectorAll('h2')].map((x) => x.textContent.trim()).find((t) => t.includes('运行历史')) ?? '',
      text: document.querySelector('.sync-run-history')?.textContent ?? '',
    }))
    hit('打开运行历史弹窗', snap.title.includes('运行历史'), snap.title)
    hit(
      '失败记录显示阶段上下文',
      snap.text.includes('准备云端目标目录') && snap.text.includes('error sending request'),
      snap.text
    )
    hit('失败明细显示文件与重试次数', snap.text.includes('a.jpg') && snap.text.includes('重试 2 次'), snap.text)
    await page.evaluate(async () => {
      const list = await (await fetch('/api/sync/tasks')).json()
      const task = (list.tasks ?? []).find((t) => t.name === '历史回归')
      if (task) {
        await fetch('/api/sync/tasks/delete', {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ id: task.id }),
        })
      }
    })
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// 入口：依次跑各节，返回各自的 { total, failed } 给 verify.mjs 计入汇总与退出码
export async function runRegressionChecks({ browser, check, errors }) {
  const picker = await pickerSection(browser, check, errors)
  const pins = await pinsSection(browser, check, errors)
  const transfers = await transfersSection(browser, check, errors)
  const escStack = await escStackSection(browser, check, errors)
  const upload = await uploadSection(browser, check, errors)
  const sort = await sortSection(browser, check, errors)
  const views = await viewsSection(browser, check, errors)
  const accounts = await accountsSection(browser, check, errors)
  const remote = await remoteSection(browser, check, errors)
  const remoteEntries = await remoteEntriesSection({ browser, check, errors })
  const accountSessions = await accountSessionSection({ browser, check, errors })
  const progress = await progressSection(browser, check, errors)
  const syncHistory = await syncHistorySection(browser, check, errors)
  return {
    picker,
    pins,
    transfers,
    escStack,
    upload,
    sort,
    views,
    accounts,
    remote,
    remoteEntries,
    accountSessions,
    progress,
    syncHistory,
  }
}

// ---------- 第十二节：操作进度弹窗 ----------
// 批量删除 / 移动 / 复制的「操作进度」弹窗（参照资源管理器）：
// - 操作开始 400ms 后仍在进行才弹（瞬完的操作不闪）；标题「删除 N 项」、计数 k / N、
//   确定态进度条随完成数推进（单调不减）、单项删掉即从列表消失；
// - 取消 = 真取消：不再发新请求、在途的等它们结算，已删的保持删除；Esc 同取消；
// - 有失败项 → 弹窗留在原地显示「N 项删除失败」与第一条原因，单项失败不再逐条 toast；
// - 移动 / 复制整批一个请求（云端异步拿不到进度）：不确定态进度条 + 「从 … 到 …」，
//   没有「取消」按钮、Esc 关不掉；复制 409 → 覆盖确认 → 重试的流程保持不变。
// 手法：拦截 /api/files/delete|move|copy 用可编排的延迟 / 状态码应答；列表用一棵
// 会随删除缩减的假树应答（删掉的要真的从树里消失，收尾刷新才不会「复活」）。
// 截图目录可用 OP_SHOT_DIR 覆盖（验收截图集中到指定目录；默认进系统临时目录）。
const OP_SHOT_DIR = process.env.OP_SHOT_DIR ?? join(tmpdir(), 'cirrus-op-progress')
const opShot = (name) => {
  mkdirSync(OP_SHOT_DIR, { recursive: true })
  return resolve(OP_SHOT_DIR, name)
}
const opSeg = (p) => p.split('/').filter(Boolean)
const opBase = (p) => opSeg(p).pop() ?? ''
const opParent = (p) => {
  const s = opSeg(p)
  s.pop()
  return '/' + s.join('/')
}
// 操作进度节的假目录树（本节私有，删 / 移 / 复各一套）
const opDir30 = (n) => Array.from({ length: n }, (_, i) => `d${String(i).padStart(2, '0')}.txt`)
const opDelTree = (n) => ({ '/': { dirs: ['deldir'], files: [] }, '/deldir': { dirs: [], files: opDir30(n) } })
const opMoveTree = () => ({
  '/': { dirs: ['dest'], files: ['m1.txt', 'm2.txt'] },
  '/dest': { dirs: [], files: [] },
})
const opCopyTree = () => ({
  '/': { dirs: ['dest'], files: ['c1.txt'] },
  '/dest': { dirs: [], files: ['c1.txt'] },
})

export async function progressSection(browser, check, errors) {
  console.log('—— 回归：操作进度弹窗 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }

  // 搭一个可编排的页面：假树 + 删除 / 移动 / 复制接口的延迟与状态码可控
  async function withProgressPage(tag, tree, run) {
    await withFreshContext(browser, async (ctx) => {
      const page = await ctx.newPage()
      await page.setViewport({ width: 1280, height: 900, deviceScaleFactor: 1 })
      // 本节会故意让接口回 4xx / 500：这类「资源加载失败」的 console 噪音不进全局失败
      page.on('pageerror', (err) => {
        errors.push(`[pageerror][${tag}] ${String(err.message ?? err).slice(0, 200)}`)
        hit(`${tag}：页面没有未捕获的异常`, false, String(err).slice(0, 160))
      })
      page.on('console', (msg) => {
        if (msg.type() !== 'error') return
        if (/Failed to load resource.*status of (4\d\d|500)/.test(msg.text())) return
        errors.push(`[console.error][${tag}] ${msg.text()}`)
      })
      await page.evaluateOnNewDocument(PAGE_INJECT)
      const fs = JSON.parse(JSON.stringify(tree))
      const calls = { list: [], del: [], move: [], copy: [] }
      const conf = { delDelay: 200, moveDelay: 0, copyDelay: 0, copyRetryDelay: 0, copyConflict: false, failDel: null }
      page.setRequestInterception(true)
      page.on('request', (req) => {
        const url = new URL(req.url())
        const p = url.pathname
        try {
          if (p === '/api/files/list') {
            const dir = url.searchParams.get('path') ?? '/'
            calls.list.push({ path: dir, t: Date.now() })
            return setTimeout(() => {
              try {
                const d = fs[dir]
                if (!d)
                  return req.respond({
                    status: 404,
                    contentType: 'application/json',
                    body: JSON.stringify({ code: 'not_found', message: '文件不存在' }),
                  })
                const items = [
                  ...d.dirs.map((name) => ({ name, kind: 'dir', size: 0, modified: '2026-01-01T00:00:00Z' })),
                  ...d.files.map((name) => ({ name, kind: 'file', size: 12, modified: '2026-01-01T00:00:00Z' })),
                ]
                req.respond({
                  status: 200,
                  contentType: 'application/json',
                  body: JSON.stringify({ path: dir, total: items.length, items }),
                })
              } catch {
                /* 页面已离开，响应无人接 */
              }
            }, 60)
          }
          if (p === '/api/files/delete' && req.method() === 'POST') {
            let path = ''
            try {
              path = JSON.parse(req.postData() ?? '{}').path ?? ''
            } catch {
              /* 按「没有路径」处理，由后续断言报告 */
            }
            calls.del.push({ path, t: Date.now() })
            return setTimeout(() => {
              try {
                if (conf.failDel && opBase(path) === conf.failDel.name)
                  return req.respond({
                    status: conf.failDel.status,
                    contentType: 'application/json',
                    body: JSON.stringify({ code: 'server_error', message: conf.failDel.message }),
                  })
                // 真的从假树里删掉：收尾的整表刷新才不会把已删项「复活」
                const dir = fs[opParent(path)]
                if (dir) dir.files = dir.files.filter((n) => n !== opBase(path))
                req.respond({ status: 200, contentType: 'application/json', body: JSON.stringify({ ok: true }) })
              } catch {
                /* 页面已离开 */
              }
            }, conf.delDelay)
          }
          if (p === '/api/files/move' && req.method() === 'POST') {
            calls.move.push({ t: Date.now() })
            return setTimeout(() => {
              try {
                req.respond({ status: 200, contentType: 'application/json', body: JSON.stringify({ ok: true }) })
              } catch {
                /* 页面已离开 */
              }
            }, conf.moveDelay)
          }
          if (p === '/api/files/copy' && req.method() === 'POST') {
            let body = {}
            try {
              body = JSON.parse(req.postData() ?? '{}')
            } catch {
              /* 按「没有清单」处理 */
            }
            calls.copy.push({ body, t: Date.now() })
            const status = body.allow_file_conflict ? 200 : conf.copyConflict ? 409 : 200
            const delay = body.allow_file_conflict ? conf.copyRetryDelay : conf.copyDelay
            return setTimeout(() => {
              try {
                req.respond({
                  status,
                  contentType: 'application/json',
                  body: JSON.stringify(
                    status === 409 ? { code: 'conflict', message: '目标存在同名文件' } : { ok: true }
                  ),
                })
              } catch {
                /* 页面已离开 */
              }
            }, delay)
          }
          if (p === '/api/transfers')
            return req.respond({ status: 200, contentType: 'application/json', body: JSON.stringify([]) })
        } catch {
          /* 页面已离开 */
        }
        return req.continue()
      })

      const h = {
        page,
        fs,
        calls,
        conf,
        toastMax: () => page.evaluate(() => window.__toastMax),
        shot: (name) => page.screenshot({ path: opShot(name) }).catch(() => {}),
      }
      try {
        await run(h)
      } catch (e) {
        hit(`${tag}：脚本执行中断`, false, String(e).slice(0, 300))
        await h.shot(`op-progress-${tag}-error.png`)
      }
    })
  }

  // 打开首页等首屏稳定；enterDir 在页内双击进入目录（不重新加载页面——剪贴板是会话内的）
  async function gotoDir(h, dir) {
    const page = h.page
    await page.goto(BASE + '/', { waitUntil: 'domcontentloaded', timeout: 90000 })
    await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, { timeout: 60000 })
    const end = Date.now() + 10000
    while (Date.now() < end && !h.calls.list.some((r) => r.path === dir)) await sleep(50)
    await sleep(350)
  }
  async function enterDir(h, dir, name) {
    await h.page.evaluate((n) => {
      document.querySelector(`[data-file-item="${n}"]`)?.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
    }, name)
    const end = Date.now() + 10000
    while (Date.now() < end && !h.calls.list.some((r) => r.path === dir)) await sleep(50)
    await sleep(350)
  }

  // 聚焦窗格根（快捷键生效的前提）；随后 Ctrl+A 全选 / Delete 删除 / Ctrl+X 剪切 / Ctrl+V 粘贴
  async function focusPane(h) {
    await h.page.evaluate(() => {
      const root = document.querySelector('[data-pane-root]')
      root?.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
      root?.focus()
    })
    await sleep(80)
  }
  async function key(h, mod, k) {
    if (mod) await h.page.keyboard.down(mod)
    await h.page.keyboard.press(k)
    if (mod) await h.page.keyboard.up(mod)
  }
  const itemCount = (h) => h.page.evaluate(() => document.querySelectorAll('[data-file-item]').length)

  // 操作进度弹窗的快照（不存在 = null）
  const opSnap = (h) =>
    h.page.evaluate(() => {
      const root = document.querySelector('[data-op-progress]')
      if (!root) return null
      const fill = document.querySelector('[data-op-fill]')
      const count = document.querySelector('[data-op-count]')
      const titleEl = root.closest('.cirrus-glass-strong')?.querySelector('h2')
      return {
        title: titleEl?.textContent.trim() ?? '',
        count: count?.textContent.trim() ?? null,
        width: fill ? parseFloat(fill.style.width) : null,
        indet: !!document.querySelector('.op-indet'),
        cancel: !!document.querySelector('[data-op-cancel]'),
        close: !!document.querySelector('[data-op-close]'),
        fail: document.querySelector('[data-op-fail]')?.textContent.trim() ?? null,
        reason: document.querySelector('[data-op-fail-reason]')?.textContent.trim() ?? null,
        fromto: document.querySelector('[data-op-fromto]')?.textContent.replace(/\s+/g, ' ').trim() ?? null,
      }
    })
  // 等包含子串的第一条 toast（PAGE_INJECT 记录每条文案出现过的最大同时条数）
  async function toastContaining(h, sub, timeout = 8000) {
    const end = Date.now() + timeout
    while (Date.now() < end) {
      const m = await h.toastMax()
      const key = Object.keys(m).find((k) => k.includes(sub))
      if (key) return { key, max: m[key] }
      await sleep(80)
    }
    return null
  }

  // P1 删除 30 项：标题 / 计数递增 / 进度条与列表单调 / 自动关闭 / 成功提示
  await withProgressPage('P1', opDelTree(30), async (h) => {
    await gotoDir(h, '/')
    await enterDir(h, '/deldir', 'deldir')
    await focusPane(h)
    await key(h, 'Control', 'a')
    await key(h, null, 'Delete')
    await sleep(200)
    // 确认框点「删除」（弹窗容器里的按钮；命令栏同名按钮不在 .cirrus-glass-strong 里）
    await h.page.waitForFunction(
      () =>
        [...document.querySelectorAll('.cirrus-glass-strong button')].some(
          (b) => b.textContent.trim() === '删除' && !b.disabled
        ),
      { timeout: 10000 }
    )
    await h.page.evaluate(() => {
      const b = [...document.querySelectorAll('.cirrus-glass-strong button')].find(
        (x) => x.textContent.trim() === '删除'
      )
      b?.click()
    })
    const snap = await waitFor(
      () => opSnap(h),
      (s) => !!s,
      '操作进度弹窗出现',
      10000
    )
    hit('P1 弹窗标题「删除 30 项」', snap.title === '删除 30 项', snap.title)
    hit('P1 可取消（有取消按钮、无关闭）', snap.cancel && !snap.close, JSON.stringify(snap))
    // 采样到弹窗关闭：计数递增、进度条与列表项单调（到过某个值就不回落）
    let okMono = true
    let grew = false
    let lastK = 0
    let lastWidth = 0
    let lastItems = 30
    let shot = false
    const end = Date.now() + 20000
    while (Date.now() < end) {
      const s = await opSnap(h)
      if (!s) break
      const k = s.count ? parseInt(s.count, 10) : 0
      const w = s.width ?? 0
      const items = await itemCount(h)
      if (w < lastWidth - 0.01 || k < lastK || items > lastItems) okMono = false
      if (k > lastK) grew = true
      lastK = k
      lastWidth = w
      lastItems = items
      if (!shot && k >= 6 && k <= 24) {
        shot = true
        await h.shot('op-progress-delete.png')
      }
      await sleep(70)
    }
    hit(
      'P1 计数递增、进度条与列表项单调不减',
      okMono && grew && lastK >= 1 && lastK <= 30,
      `末次 k=${lastK} 宽=${lastWidth}% 列表=${lastItems}`
    )
    hit('P1 删除进行中列表项逐渐消失（截到中途）', shot, shot ? '已截' : '没截到')
    await waitFor(
      () => opSnap(h),
      (s) => s === null,
      '结束后弹窗自动关闭',
      10000
    )
    const t = await toastContaining(h, '已删除 30 项')
    hit('P1 结束提示「已删除 30 项」', !!t, JSON.stringify(await h.toastMax()))
    hit('P1 结束后列表清空', (await itemCount(h)) === 0, `剩 ${await itemCount(h)} 项`)
  })

  // P2 点「取消」：弹窗立刻关（不等在途请求）、不再发新请求、在途的照常结算、提示含「已取消」、剩余项还在
  await withProgressPage('P2', opDelTree(30), async (h) => {
    // 每个请求 1200ms：第一批 8 个在 1200ms 时结算，worker 随即发出第二批 8 个——
    // 此时点「取消」，在途的 8 个还要约 1200ms 才结算，正好用来验「立刻关窗」
    h.conf.delDelay = 1200
    await gotoDir(h, '/')
    await enterDir(h, '/deldir', 'deldir')
    await focusPane(h)
    await key(h, 'Control', 'a')
    await key(h, null, 'Delete')
    await h.page.waitForFunction(
      () =>
        [...document.querySelectorAll('.cirrus-glass-strong button')].some(
          (b) => b.textContent.trim() === '删除' && !b.disabled
        ),
      { timeout: 10000 }
    )
    await h.page.evaluate(() => {
      const b = [...document.querySelectorAll('.cirrus-glass-strong button')].find(
        (x) => x.textContent.trim() === '删除'
      )
      b?.click()
    })
    await waitFor(
      () => opSnap(h),
      (s) => !!s && parseInt(s.count ?? '0', 10) >= 4,
      '进行到至少 4 项',
      15000
    )
    await h.page.evaluate(() => document.querySelector('[data-op-cancel]')?.click())
    // 取消 = 立刻关窗：不等在途的第二批 8 个（此刻它们才发出）
    await sleep(300)
    const goneAt = (await opSnap(h)) === null
    hit('P2 点「取消」后弹窗立刻关闭（不等在途请求）', goneAt, goneAt ? '' : '300ms 后弹窗还在')
    const after = h.calls.del.length
    await sleep(600)
    const later = h.calls.del.length
    hit('P2 取消后删除请求数不再增长', after === later && after < 30, `取消后 ${after} → 0.9s 后 ${later} / 30`)
    // 在途的 8 个照常结算并计入：提示是「已删除 16 项，已取消」
    const t = await toastContaining(h, '已删除 16 项，已取消', 15000)
    hit('P2 在途的 8 个照常结算，提示「已删除 16 项，已取消」', !!t, JSON.stringify(await h.toastMax()))
    const items = await itemCount(h)
    const left = h.fs['/deldir'].files.length
    hit(
      'P2 剩余项还在（列表与假树一致、非全删）',
      items === left && left > 0 && left < 30,
      `列表 ${items} / 树 ${left}`
    )
  })

  // P3 进行到一半按 Esc = 取消（若 Esc 只是关弹窗不取消，删除会继续跑完全部 → 树被删光）
  await withProgressPage('P3', opDelTree(30), async (h) => {
    h.conf.delDelay = 220
    await gotoDir(h, '/')
    await enterDir(h, '/deldir', 'deldir')
    await focusPane(h)
    await key(h, 'Control', 'a')
    await key(h, null, 'Delete')
    await h.page.waitForFunction(
      () =>
        [...document.querySelectorAll('.cirrus-glass-strong button')].some(
          (b) => b.textContent.trim() === '删除' && !b.disabled
        ),
      { timeout: 10000 }
    )
    await h.page.evaluate(() => {
      const b = [...document.querySelectorAll('.cirrus-glass-strong button')].find(
        (x) => x.textContent.trim() === '删除'
      )
      b?.click()
    })
    await waitFor(
      () => opSnap(h),
      (s) => !!s && parseInt(s.count ?? '0', 10) >= 4,
      '进行到至少 4 项',
      15000
    )
    await h.page.keyboard.press('Escape')
    await sleep(700)
    const after = h.calls.del.length
    await sleep(600)
    const later = h.calls.del.length
    hit('P3 Esc 后删除请求数不再增长', after === later && after < 30, `Esc 后 ${after} → 1.3s 后 ${later} / 30`)
    await waitFor(
      () => opSnap(h),
      (s) => s === null,
      'Esc 取消后弹窗关闭',
      10000
    )
    const t = await toastContaining(h, '已取消')
    hit('P3 提示含「已取消」', !!t, JSON.stringify(await h.toastMax()))
    const left = h.fs['/deldir'].files.length
    hit('P3 剩余项还在（删除确实停了）', left > 0 && left < 30, `树剩 ${left}`)
  })

  // P4 快速删除（400ms 内结束）：弹窗从未出现，照常提示成功
  await withProgressPage('P4', opDelTree(8), async (h) => {
    h.conf.delDelay = 0
    await gotoDir(h, '/')
    await enterDir(h, '/deldir', 'deldir')
    await focusPane(h)
    await key(h, 'Control', 'a')
    await key(h, null, 'Delete')
    await h.page.waitForFunction(
      () =>
        [...document.querySelectorAll('.cirrus-glass-strong button')].some(
          (b) => b.textContent.trim() === '删除' && !b.disabled
        ),
      { timeout: 10000 }
    )
    await h.page.evaluate(() => {
      const b = [...document.querySelectorAll('.cirrus-glass-strong button')].find(
        (x) => x.textContent.trim() === '删除'
      )
      b?.click()
    })
    let appeared = false
    const end = Date.now() + 700
    while (Date.now() < end) {
      if (await opSnap(h)) {
        appeared = true
        break
      }
      await sleep(40)
    }
    hit('P4 快速删除弹窗从未出现', !appeared, appeared ? '弹窗出现过' : '')
    const t = await toastContaining(h, '已删除 8 项')
    hit('P4 照常提示「已删除 8 项」', !!t, JSON.stringify(await h.toastMax()))
    hit('P4 列表清空', (await itemCount(h)) === 0, `剩 ${await itemCount(h)} 项`)
  })

  // P4b 单项删除、接口 1000ms：单项的阈值是 2 秒——真机上单个删除请求 0.6~1.4 秒，
  // 「0 / 1 项」的进度条没有信息量，弹半秒就关像闪烁；1 秒的请求不弹窗，照常提示
  await withProgressPage('P4b', opDelTree(1), async (h) => {
    h.conf.delDelay = 1000
    await gotoDir(h, '/')
    await enterDir(h, '/deldir', 'deldir')
    await focusPane(h)
    await key(h, 'Control', 'a')
    await key(h, null, 'Delete')
    await h.page.waitForFunction(
      () =>
        [...document.querySelectorAll('.cirrus-glass-strong button')].some(
          (b) => b.textContent.trim() === '删除' && !b.disabled
        ),
      { timeout: 10000 }
    )
    await h.page.evaluate(() => {
      const b = [...document.querySelectorAll('.cirrus-glass-strong button')].find(
        (x) => x.textContent.trim() === '删除'
      )
      b?.click()
    })
    let appeared = false
    const end = Date.now() + 1700
    while (Date.now() < end) {
      if (await opSnap(h)) {
        appeared = true
        break
      }
      await sleep(40)
    }
    hit('P4b 单项删除（1 秒的请求）弹窗从未出现', !appeared, appeared ? '弹窗出现过' : '')
    const t = await toastContaining(h, '已删除')
    hit('P4b 照常提示「已删除」', !!t, JSON.stringify(await h.toastMax()))
    hit('P4b 列表清空', (await itemCount(h)) === 0, `剩 ${await itemCount(h)} 项`)
  })

  // P5 移动：不确定态 + 「从 … 到 …」、无取消按钮、Esc 关不掉、请求返回后关闭
  await withProgressPage('P5', opMoveTree(), async (h) => {
    // 延迟给足：Esc 关不掉的断言要在请求还在途时做完
    h.conf.moveDelay = 2500
    await gotoDir(h, '/')
    // 单击 m1 + shift 单击 m2 → 选中两个文件（目录 dest 在列表前面，不选它才能剪出目录）
    await h.page.evaluate(() =>
      document.querySelector('[data-file-item="m1.txt"]')?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    )
    await sleep(80)
    await h.page.evaluate(() =>
      document
        .querySelector('[data-file-item="m2.txt"]')
        ?.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }))
    )
    await sleep(120)
    await focusPane(h)
    await key(h, 'Control', 'x')
    await sleep(150)
    await enterDir(h, '/dest', 'dest')
    await focusPane(h)
    await key(h, 'Control', 'v')
    const snap = await waitFor(
      () => opSnap(h),
      (s) => !!s,
      '移动的进度弹窗出现',
      15000
    )
    hit('P5 标题「移动 2 项」', snap.title === '移动 2 项', snap.title)
    hit('P5 「从 / 到 /dest」一行', snap.fromto === '从 / 到 /dest', snap.fromto ?? '缺')
    hit('P5 不确定态进度条（无确定填充）', snap.indet && snap.width === null, JSON.stringify(snap))
    hit('P5 没有取消 / 关闭按钮', !snap.cancel && !snap.close, JSON.stringify(snap))
    await h.shot('op-progress-move.png')
    await h.page.keyboard.press('Escape')
    await sleep(300)
    hit('P5 Esc 关不掉', !!(await opSnap(h)), (await opSnap(h)) ? '还在' : '被关掉了')
    await waitFor(
      () => opSnap(h),
      (s) => s === null,
      '移动返回后弹窗关闭',
      10000
    )
    const t = await toastContaining(h, '已移动 2 项')
    hit('P5 完成提示「已移动 2 项」', !!t, JSON.stringify(await h.toastMax()))
    hit('P5 只发了一个移动请求', h.calls.move.length === 1, `发了 ${h.calls.move.length} 个`)
  })

  // P6 一项返回 500：弹窗留在原地显示失败数与原因、按钮变「关闭」、不逐条弹 toast
  await withProgressPage('P6', opDelTree(12), async (h) => {
    h.conf.delDelay = 260
    h.conf.failDel = { name: 'd05.txt', status: 500, message: '云端暂时不可用，请稍后再试' }
    await gotoDir(h, '/')
    await enterDir(h, '/deldir', 'deldir')
    await focusPane(h)
    await key(h, 'Control', 'a')
    await key(h, null, 'Delete')
    await h.page.waitForFunction(
      () =>
        [...document.querySelectorAll('.cirrus-glass-strong button')].some(
          (b) => b.textContent.trim() === '删除' && !b.disabled
        ),
      { timeout: 10000 }
    )
    await h.page.evaluate(() => {
      const b = [...document.querySelectorAll('.cirrus-glass-strong button')].find(
        (x) => x.textContent.trim() === '删除'
      )
      b?.click()
    })
    const failSnap = await waitFor(
      () => opSnap(h),
      (s) => !!s && !!s.fail,
      '失败停留态出现',
      20000
    )
    hit('P6 失败行「1 项删除失败」', failSnap.fail === '1 项删除失败', failSnap.fail ?? '缺')
    hit('P6 显示第一条失败原因', (failSnap.reason ?? '').includes('云端'), failSnap.reason ?? '缺')
    hit('P6 按钮变「关闭」、没有取消', !!failSnap.close && !failSnap.cancel, JSON.stringify(failSnap))
    await h.shot('op-progress-fail.png')
    const errToasts = Object.keys(await h.toastMax()).filter((k) => k.includes('失败'))
    hit('P6 单项失败不逐条弹 toast', errToasts.length === 0, JSON.stringify(errToasts))
    // 失败停留态下 Esc = 关闭（走 dismiss，不是取消）：弹窗消失，且收尾照常进行——
    // 走错分支就是「弹窗等关闭、批量等 dismiss」互相等死，后面的列表断言会超时
    await h.page.keyboard.press('Escape')
    await waitFor(
      () => opSnap(h),
      (s) => s === null,
      '失败停留态按 Esc 后弹窗关闭',
      10000
    )
    // 11 项删除成功、只有失败的 d05.txt 留下（收尾刷新按假树重列）
    const left = await h.page.evaluate(() =>
      [...document.querySelectorAll('[data-file-item]')].map((el) => el.getAttribute('data-file-item')).join(',')
    )
    hit('P6 未删的项保留（只剩失败的 d05.txt）', left === 'd05.txt', `剩 ${left}`)
  })

  // P7 复制 409 → 覆盖确认 → 重试（流程保持不变；重试带 allow_file_conflict）
  await withProgressPage('P7', opCopyTree(), async (h) => {
    // 延迟给足：Esc 关不掉的断言要在请求还在途时做完
    h.conf.copyDelay = 2500
    h.conf.copyConflict = true
    await gotoDir(h, '/')
    await h.page.evaluate(() =>
      document.querySelector('[data-file-item="c1.txt"]')?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    )
    await sleep(120)
    await focusPane(h)
    await key(h, 'Control', 'c')
    await sleep(150)
    await enterDir(h, '/dest', 'dest')
    await focusPane(h)
    await key(h, 'Control', 'v')
    const snap = await waitFor(
      () => opSnap(h),
      (s) => !!s,
      '复制的进度弹窗出现',
      15000
    )
    hit('P7 标题「复制 1 项」', snap.title === '复制 1 项', snap.title)
    hit(
      'P7 「从 / 到 /dest」+ 不确定态 + 无取消',
      snap.fromto === '从 / 到 /dest' && snap.indet && !snap.cancel,
      JSON.stringify(snap)
    )
    await h.page.keyboard.press('Escape')
    await sleep(300)
    hit('P7 Esc 关不掉', !!(await opSnap(h)), (await opSnap(h)) ? '还在' : '被关掉了')
    await waitFor(
      () => opSnap(h),
      (s) => s === null,
      '409 后进度弹窗关闭',
      10000
    )
    await h.page.waitForFunction(
      () =>
        [...document.querySelectorAll('.cirrus-glass-strong button')].some(
          (b) => b.textContent.trim() === '覆盖复制' && !b.disabled
        ),
      { timeout: 10000 }
    )
    // 覆盖确认后的重试同样有进度弹窗（与首次请求同一套），不是确认框一关就没了反馈
    h.conf.copyRetryDelay = 2500
    await h.page.evaluate(() => {
      const b = [...document.querySelectorAll('.cirrus-glass-strong button')].find(
        (x) => x.textContent.trim() === '覆盖复制'
      )
      b?.click()
    })
    const retry = await waitFor(
      () => opSnap(h),
      (s) => !!s,
      '重试的进度弹窗出现',
      10000
    )
    hit(
      'P7 覆盖重试也有进度弹窗「复制 1 项」（不确定态、无取消）',
      retry.title === '复制 1 项' && retry.indet && !retry.cancel,
      JSON.stringify(retry)
    )
    await waitFor(
      () => opSnap(h),
      (s) => s === null,
      '重试返回后弹窗关闭',
      10000
    )
    hit(
      'P7 重试带 allow_file_conflict（共 2 次请求）',
      h.calls.copy.length === 2 && h.calls.copy[1].body.allow_file_conflict === true,
      JSON.stringify(h.calls.copy.map((c) => c.body))
    )
    // 复制成功的 toast 是「已复制」（单项不带数量），与 Ctrl+C 时的「已复制 1 项」可区分
    const m = await h.toastMax()
    hit('P7 覆盖复制成功提示「已复制」', (m['已复制'] ?? 0) >= 1, JSON.stringify(Object.keys(m)))
  })

  // P8 复制 409 → 覆盖确认框被 Esc 取消：确认框关闭、不发重试、不提示。
  // 这条收尾（dialogs.ts 里盯「这一层还在不在栈里」的 watch）此前对不上栈里的请求、从未生效，
  // 是 dialogs.open 改 markRaw 之后才第一次工作的——这里是它的行为保护，不是缺陷探测
  //（取消后的可见表现本来就与「收尾没跑」一样，差别只在那次复制是否永远挂着）。
  await withProgressPage('P8', opCopyTree(), async (h) => {
    h.conf.copyConflict = true
    await gotoDir(h, '/')
    await h.page.evaluate(() =>
      document.querySelector('[data-file-item="c1.txt"]')?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    )
    await sleep(120)
    await focusPane(h)
    await key(h, 'Control', 'c')
    await sleep(150)
    await enterDir(h, '/dest', 'dest')
    await focusPane(h)
    await key(h, 'Control', 'v')
    await h.page.waitForFunction(
      () =>
        [...document.querySelectorAll('.cirrus-glass-strong button')].some(
          (b) => b.textContent.trim() === '覆盖复制' && !b.disabled
        ),
      { timeout: 10000 }
    )
    await h.page.keyboard.press('Escape')
    await sleep(600)
    const stillConfirm = await h.page.evaluate(() =>
      [...document.querySelectorAll('.cirrus-glass-strong button')].some((b) => b.textContent.trim() === '覆盖复制')
    )
    hit('P8 Esc 后覆盖确认框关闭', !stillConfirm, stillConfirm ? '还在' : '')
    hit('P8 Esc 取消后没有发重试请求', h.calls.copy.length === 1, `共 ${h.calls.copy.length} 次`)
    const m = await h.toastMax()
    hit('P8 Esc 取消后没有成功提示「已复制」', !m['已复制'], JSON.stringify(Object.keys(m)))
  })

  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}
