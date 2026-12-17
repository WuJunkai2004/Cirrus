// 无头回归四节：「选择云端文件夹」对话框 + 侧栏「已固定」项高亮 + 传输进度显示 + 叠放弹窗的 Esc。
// 由 verify.mjs 在原有各节之后调用（这些检查源自修复界面 bug 时的实测脚本）。
//
// 手法：对页面拦截 /api/files/list，用一棵假目录树应答（延迟可控，用来模拟慢网），
// 不依赖 mock 的数据、也不碰任何真实后端。
//
// 隔离约定（勿破坏）：
// - 每节各开一个独立的隐身上下文（createBrowserContext）：预置的 localStorage 与
//   请求拦截都只活在各自上下文里，节末随上下文一起销毁，不会漏进其他节或下一遍运行；
// - 本模块新产生的截图一律落在临时目录，不进 frontend/verify-*.png。
import { resolve } from 'node:path'

const BASE = 'http://127.0.0.1:5173'
// 临时截图目录：只在排查失败时看，不进仓库
const TMP_SHOT_DIR = 'C:/Users/user/AppData/Local/Temp/opencode'
const tmpShot = (name) => resolve(TMP_SHOT_DIR, name)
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
    setTimeout(() => {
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
    }, hold.get(p) ?? delayMs)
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
function wireErrors(page, tag, hit, errors) {
  page.on('pageerror', (err) => {
    errors.push(`[pageerror][${tag}] ${String(err.message ?? err).slice(0, 200)}`)
    hit(`${tag}：页面没有未捕获的异常`, false, String(err).slice(0, 160))
  })
  page.on('console', (msg) => {
    if (msg.type() === 'error') errors.push(`[console.error][${tag}] ${msg.text()}`)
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
        (t, r) =>
          [...document.querySelectorAll(r)].find((b) => b.textContent.trim() === t || b.title === t) ?? null,
        text,
        root,
      )
      const el = handle.asElement()
      if (!el) throw new Error(`找不到按钮：${text}`)
      await el.click()
    }

    const rowHandle = async (name) => {
      const h = await page.evaluateHandle(
        (n) =>
          [...document.querySelectorAll('div.h-64 button.menu-item')].find(
            (b) => b.textContent.trim() === n,
          ) ?? null,
        name,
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
        '进入手机图片',
      )
      hit(
        'T2 双击进入 /手机图片（不是 /手机图片/手机图片）',
        s.path === '/手机图片' && names(s) === '初音,截图',
        `${s.path} | ${names(s)}`,
      )
      hit('T2 /手机图片 只请求一次', count('/手机图片') === 1, `实际 ${count('/手机图片')} 次`)
      hit(
        'T2 没有请求任何嵌套路径',
        !requests.some((r) => r.path.includes('手机图片/手机图片')),
        requests.map((r) => r.path).join(' '),
      )
      hit('T2 进入后选中已清空', s.rows.every((r) => !r.selected))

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
        `${s.path} | ${names(s)}`,
      )
      hit('T3 /手机图片/初音 只请求一次', count('/手机图片/初音') === 1, `实际 ${count('/手机图片/初音')} 次`)
      hit(
        'T3 没有请求嵌套路径',
        !requests.some((r) => r.path.includes('初音/初音')),
        requests.map((r) => r.path).join(' '),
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
          (b) => b.textContent.trim() === '文档',
        )
        row.querySelector('svg:last-child').dispatchEvent(new MouseEvent('click', { bubbles: true }))
      })
      s = await waitFor(
        state,
        (s) => s.crumbs.join() === '根目录,文档' && !s.text.includes('加载中'),
        '箭头进入文档',
      )
      hit('T7 行尾箭头单击进入 /文档', s.path === '/文档' && names(s) === '工作', s.path)

      // T8 行上回车 = 进入
      await page.evaluate(() => {
        const row = [...document.querySelectorAll('div.h-64 button.menu-item')].find(
          (b) => b.textContent.trim() === '工作',
        )
        row.focus()
      })
      await page.keyboard.press('Enter')
      s = await waitFor(
        state,
        (s) => s.crumbs.join() === '根目录,文档,工作' && !s.text.includes('加载中'),
        '回车进入工作',
      )
      hit('T8 行上回车进入 /文档/工作', s.path === '/文档/工作', s.path)

      // T9 Esc 关闭选择器
      await page.keyboard.press('Escape')
      await sleep(200)
      hit('T9 Esc 关闭选择器', !(await state()).open)
      hit(
        'T9 全程没有请求过不存在的路径',
        requests.every((r) => r.path in FS),
        requests.map((r) => r.path).join(' '),
      )
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('picker-error.png') }).catch(() => {})
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第二节：侧栏「已固定」项高亮（PinnedList） ----------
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
          [...el.querySelectorAll('button')].some((b) => b.textContent.trim() === '根目录'),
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
      page.evaluate(
        (t) => {
          // 同 snap()：先按「含根目录按钮」找到地址栏，再点其中的面包屑
          const bar = [...document.querySelectorAll('.no-scrollbar')].find((el) =>
            [...el.querySelectorAll('button')].some((b) => b.textContent.trim() === '根目录'),
          )
          ;[...bar.querySelectorAll('button')].find((b) => b.textContent.trim() === t).click()
        },
        text,
      )

    try {
      await page.goto(BASE + '/', { waitUntil: 'networkidle2', timeout: 90000 })
      await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, {
        timeout: 30000,
      })
      let s = await snap()
      hit('P1 在根目录：没有固定项高亮', s.pinsActive.length === 0 && s.crumbs === '根目录', `${s.pinsActive} | ${s.crumbs}`)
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
        `${s.pinsActive} | ${s.crumbs}`,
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
// 进行中显示实际进度。
async function transfersSection(browser, check, errors) {
  console.log('—— 回归：传输进度显示 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 900, deviceScaleFactor: 1 })
    wireErrors(page, '传输', hit, errors)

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
    // 与真实后端 /api/transfers 的字段一致；T-done-empty 就是真实账号上存在的那种条目
    const TASKS = [
      mk('T-done-empty', 'sync', 'finished', 0, 0, { note: '3 项已存在，已跳过' }),
      mk('T-done-full', 'upload', 'finished', 1000, 1000),
      mk('T-done-short', 'download', 'finished', 1000, 990),
      mk('T-failed-empty', 'upload', 'failed', 0, 0, { error: '网络错误' }),
      mk('T-failed-part', 'download', 'failed', 1000, 400, { error: '网络错误' }),
      mk('T-cancelled', 'upload', 'cancelled', 0, 0),
      mk('T-running', 'download', 'running', 1000, 250),
    ]

    page.setRequestInterception(true)
    page.on('request', (req) => {
      const url = new URL(req.url())
      try {
        if (url.pathname === '/api/transfers' && req.method() === 'GET')
          return req.respond({ status: 200, contentType: 'application/json', body: JSON.stringify(TASKS) })
        // 事件通道给空流：不让 mock 的 SSE 事件混进来（EventSource 会照常自动重连）
        if (url.pathname === '/api/events')
          return req.respond({ status: 200, contentType: 'text/event-stream', body: '' })
      } catch {
        /* 页面已离开，响应无人接 */
      }
      return req.continue()
    })

    // 取某个作用域里一个任务块的文本与条宽（任务块 = 名称 span 的上两级）
    const block = (scopeSel, title) =>
      page.evaluate(
        (scopeSel, title) => {
          const scope = scopeSel ? document.querySelector(scopeSel) : document
          if (!scope) return null
          const span = [...scope.querySelectorAll('span[title]')].find(
            (s) => s.title === title && s.textContent.trim() === title,
          )
          if (!span) return null
          const el = span.parentElement.parentElement
          const bar = el.querySelector('[style*="width"]')
          return { text: el.textContent.replace(/\s+/g, ' ').trim(), width: bar ? bar.style.width : null }
        },
        scopeSel,
        title,
      )
    async function waitBlock(scopeSel, title, timeout = 10000) {
      const end = Date.now() + timeout
      while (Date.now() < end) {
        const b = await block(scopeSel, title)
        if (b) return b
        await sleep(50)
      }
      throw new Error(`等待超时：${scopeSel ?? '页面'} 里没找到 ${title}`)
    }

    // 对一个作用域（传输页整个文档 / 传输坞面板）断言全部 7 种任务形状
    async function assertAll(label, scopeSel) {
      let b = await waitBlock(scopeSel, 'T-done-empty')
      hit(
        `${label} 已完成且无字节：没有 0%、没有字节数，保留「已完成」与备注`,
        !b.text.includes('0%') && !b.text.includes('0 B') && b.text.includes('已完成') && b.text.includes('已跳过') && b.width === null,
        b.text,
      )
      b = await waitBlock(scopeSel, 'T-done-full')
      hit(`${label} 已完成（processed = total）：100%`, b.text.includes('100%') && b.width === '100%', `${b.text} | 条宽 ${b.width}`)
      b = await waitBlock(scopeSel, 'T-done-short')
      hit(`${label} 已完成但字节数略少：仍按 100%`, b.text.includes('100%') && b.width === '100%', `${b.text} | 条宽 ${b.width}`)
      b = await waitBlock(scopeSel, 'T-failed-empty')
      hit(
        `${label} 失败且无字节：不画条、没有百分比，保留错误`,
        !b.text.includes('%') && !b.text.includes('0 B') && b.text.includes('失败') && b.text.includes('网络错误') && b.width === null,
        b.text,
      )
      b = await waitBlock(scopeSel, 'T-failed-part')
      hit(`${label} 失败有进度：显示实际 40%`, b.text.includes('40%') && b.width === '40%', `${b.text} | 条宽 ${b.width}`)
      b = await waitBlock(scopeSel, 'T-cancelled')
      hit(`${label} 已取消且无字节：没有百分比`, !b.text.includes('%') && b.text.includes('已取消'), b.text)
      b = await waitBlock(scopeSel, 'T-running')
      hit(`${label} 进行中：显示实际 25%`, b.text.includes('25%') && b.width === '25%', `${b.text} | 条宽 ${b.width}`)
      const whole = await page.evaluate(
        (s) => (document.querySelector(s) ?? document.body).textContent.replace(/\s+/g, ' '),
        scopeSel ?? 'body',
      )
      // 「100%」里天然含有子串「0%」，要匹配独立的 0%（第一版断言就栽在这上面）
      hit(
        `${label} 整个区域不出现独立的「0%」`,
        !/(^|\D)0%/.test(whole),
        (whole.match(/.{0,12}(^|\D)0%.{0,6}/) ?? [''])[0],
      )
    }

    try {
      await page.goto(BASE + '/', { waitUntil: 'domcontentloaded', timeout: 90000 })
      await page.waitForFunction(
        () => [...document.querySelectorAll('aside button')].some((b) => b.textContent.trim() === '传输' || b.title === '传输'),
        { timeout: 60000 },
      )
      await page.evaluate(() =>
        [...document.querySelectorAll('aside button')]
          .find((b) => b.textContent.trim() === '传输' || b.title === '传输')
          .click(),
      )
      await waitBlock(null, 'T-done-empty')
      await sleep(300)
      await assertAll('传输页', null)
      await page.screenshot({ path: tmpShot('transfer-view.png') })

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
      await waitBlock('#dock-panel', 'T-done-empty')
      await sleep(400)
      await assertAll('传输坞', '#dock-panel')
      await page.screenshot({ path: tmpShot('transfer-dock.png') })
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('transfer-error.png') }).catch(() => {})
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// ---------- 第四节：叠放弹窗的 Esc ----------
// 曾经的 bug：同步任务编辑器上叠开「选择云端文件夹」后按 Esc，两层一起关。
// 现在的约定：Esc 只关最上面一层，再按一次才关下一层（判定在 GlassModal 的弹窗栈）。
// 界面上真实存在的两层组合就是这一处（编辑器是视图级弹窗，选择器是 dialogs store 的
// 弹窗；store 同一时间只放一个弹窗，store 弹窗之间叠不开，属性上再开确认框并不存在）。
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
        (t, r) =>
          [...document.querySelectorAll(r)].find((b) => b.textContent.trim() === t || b.title === t) ?? null,
        text,
        root,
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
        { timeout: 15000 },
      )
      await page.evaluate(() => {
        const bar = [...document.querySelectorAll('.no-scrollbar')].find((el) =>
          [...el.querySelectorAll('button')].some((b) => b.textContent.trim() === '根目录'),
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
            el.getAttribute('data-file-item'),
          ),
          focusInPane: document.activeElement?.hasAttribute('data-pane-root') === true,
        }))
      const f7 = await waitFor(fsSnap, (f) => f.preview, '预览打开')
      hit(
        'E7 双击文件行打开预览：预览开着、焦点在窗格根、选区仍是该文件',
        f7.focusInPane && f7.selected.join() === 'a.txt',
        JSON.stringify(f7),
      )
      await page.screenshot({ path: tmpShot('esc-stack-preview.png') })

      await page.keyboard.press('Delete')
      await sleep(400)
      const f8 = await fsSnap()
      hit(
        'E8 预览开着按 Delete：预览还在、不弹确认框、不发删除请求',
        f8.preview && !f8.confirm && deletePosts.length === 0,
        `${JSON.stringify(f8)} | 删除请求 ${deletePosts.length} 次`,
      )

      await page.keyboard.press('Escape')
      const f9 = await waitFor(fsSnap, (f) => !f.preview, 'Esc 关闭预览')
      hit('E9 Esc 只关预览：选区保持不变', !f9.preview && !f9.confirm && f9.selected.join() === 'a.txt', JSON.stringify(f9))
    } catch (e) {
      hit('脚本执行中断', false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot('esc-stack-error.png') }).catch(() => {})
    }
  })
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}

// 入口：依次跑四节，返回各自的 { total, failed } 给 verify.mjs 计入汇总与退出码
export async function runRegressionChecks({ browser, check, errors }) {
  const picker = await pickerSection(browser, check, errors)
  const pins = await pinsSection(browser, check, errors)
  const transfers = await transfersSection(browser, check, errors)
  const escStack = await escStackSection(browser, check, errors)
  return { picker, pins, transfers, escStack }
}
