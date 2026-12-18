// 远程会话回归一节：Cirrus 支持从公网域名 / 别的机器打开后，依赖「运行 Cirrus 那台
// 电脑」的本机桌面与本地文件系统的入口必须直接隐藏（不渲染；后端对这些接口一律
// 403 {code:"local_only"}）：
// - 文件右键菜单 / 图片页右键菜单里的「下载到…」（下载到本机文件夹）
// - 「新建」下拉里的「上传文件」「上传文件夹」（系统选择器上传）
// - 同步任务编辑器里本机文件夹的「选择」按钮（路径输入框保留，仍可手输）
// 正常（本机）地址下这些入口必须照常存在——别把本机的功能藏没了。
//
// 自包含的一节：导出 remoteSection({ browser, check, errors })，返回 { total, failed }，
// 由主脚本（verify.mjs）接线调用。只在设置了 CIRRUS_VERIFY_REMOTE_BASE（一个主机名
// 不是回环名的前端地址，用来模拟远程会话）时执行远程侧用例，否则打印「跳过」；
// 正常地址仍从 CIRRUS_VERIFY_BASE 读（默认 http://127.0.0.1:5173）。
//
// 第二个 dev 服务器这样起（回环别名 127.0.0.2，不暴露到局域网）：
//   CIRRUS_API_TARGET=http://127.0.0.1:13901 CIRRUS_VITE_HOST=127.0.0.2 npx vite --port 5174 --strictPort
//   CIRRUS_VERIFY_REMOTE_BASE=http://127.0.0.2:5174 npm run verify
// 必须用环境变量 CIRRUS_VITE_HOST 而不是 `--host`：vite.config.ts 据此把依赖缓存分到
// node_modules/.vite-127.0.0.2，两个服务器共用 node_modules/.vite 时预优化会互相覆盖。
//
// 与 verify-regressions.mjs 同一套隔离约定（勿破坏）：
// - 每个场景各开一个独立的隐身上下文（createBrowserContext），节末随上下文销毁；
// - 本模块新产生的截图一律落在临时目录，不进 frontend/verify-*.png。
import { mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

// 正常地址：默认 vite dev(5173)
const BASE = (process.env.CIRRUS_VERIFY_BASE ?? 'http://127.0.0.1:5173').replace(/\/+$/, '')
// 远程模拟地址：主机名不能是本机回环名（utils/remote.ts 按 localhost / ::1 /
// 127.0.0.1 / *.localhost 判本机），否则前端不会进入远程形态
const REMOTE_BASE = (process.env.CIRRUS_VERIFY_REMOTE_BASE ?? '').replace(/\/+$/, '')

// 临时截图目录：只在排查失败时看，不进仓库（系统临时目录，不依赖用户名）
const TMP_SHOT_DIR = join(tmpdir(), 'cirrus-verify')
const tmpShot = (name) => {
  mkdirSync(TMP_SHOT_DIR, { recursive: true })
  return resolve(TMP_SHOT_DIR, name)
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

// 独立隐身上下文：localStorage 与页面状态都随上下文销毁，场景互不可见
async function withFreshContext(browser, run) {
  const ctx = await browser.createBrowserContext()
  try {
    await run(ctx)
  } finally {
    await ctx.close().catch(() => {})
  }
}

// 运行时错误并入 errors（参与主脚本退出码）；同时本地留一份，供「无控制台报错」断言
function wireErrors(page, tag, errors) {
  const local = []
  page.on('pageerror', (err) => {
    errors.push(`[pageerror][${tag}] ${String(err.message ?? err).slice(0, 200)}`)
    local.push(`pageerror: ${String(err).slice(0, 120)}`)
  })
  page.on('console', (msg) => {
    if (msg.type() === 'error') {
      errors.push(`[console.error][${tag}] ${msg.text()}`)
      local.push(msg.text().slice(0, 120))
    }
  })
  return local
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

// 文字必须按「独立条目」精确相等匹配：右键菜单里「下载」「下载到…」并存，子串匹配会互相误伤
const hasExact = (texts, label) => texts.some((t) => t === label)

/**
 * 一个场景 = 一个前端地址 + 期望形态：
 * - expect = 'hidden'：远程会话，本机入口一律不出现；
 * - expect = 'shown'：本机会话，入口照常在（回归保护）。
 * 四个检查点：文件右键菜单、「新建」下拉、图片页右键菜单、同步任务编辑器。
 */
async function entriesScenario(browser, hit, errors, tag, base, expect) {
  const hidden = expect === 'hidden'
  const T = (name) => `${tag} ${name}`
  await withFreshContext(browser, async (ctx) => {
    const page = await ctx.newPage()
    await page.setViewport({ width: 1280, height: 820, deviceScaleFactor: 1 })
    const consoleErrors = wireErrors(page, tag, errors)

    // 右键菜单渲染在 [data-menu-panel] 浮层里；Dropdown（「新建」）的面板没有这个标记，
    // 单独按全局 .menu-item 读（读它之前右键菜单已关闭，不会混入）
    const menuTexts = () =>
      page.evaluate(() =>
        [...document.querySelectorAll('[data-menu-panel] .menu-item')].map((el) =>
          el.textContent.replace(/\s+/g, ' ').trim(),
        ),
      )
    const dropdownTexts = () =>
      page.evaluate(() =>
        [...document.querySelectorAll('.menu-item')].map((el) => el.textContent.replace(/\s+/g, ' ').trim()),
      )
    const menuOpen = () => page.evaluate(() => document.querySelectorAll('[data-menu-panel]').length > 0)
    const sideButton = (title) =>
      page.evaluate((t) => {
        const btn = document.querySelector(`aside nav button[title="${t}"]`)
        if (!btn) throw new Error(`找不到侧栏入口：${t}`)
        btn.click()
      }, title)

    try {
      await page.goto(`${base}/`, { waitUntil: 'networkidle2', timeout: 90000 })
      await page.waitForFunction(() => document.querySelectorAll('[data-file-item]').length > 0, {
        timeout: 30000,
      })

      // —— 检查点 1：文件右键菜单的「下载到…」——
      await page.click('[data-file-item="readme.txt"]', { button: 'right' })
      // 「下载」（流式下发）在远程会话照常保留，用它当「菜单已打开」的锚点
      await waitFor(menuTexts, (t) => hasExact(t, '下载'), '文件右键菜单打开')
      const fileMenu = await menuTexts()
      hit(
        T(hidden ? 'R1 远程：文件右键菜单没有「下载到…」' : 'L1 本机：文件右键菜单有「下载到…」'),
        hidden ? !hasExact(fileMenu, '下载到…') : hasExact(fileMenu, '下载到…'),
        fileMenu.join(' | '),
      )
      hit(T('文件右键菜单的「下载」（流式下发）保留'), hasExact(fileMenu, '下载'), fileMenu.join(' | '))
      await page.screenshot({ path: tmpShot(`remote-${tag}-file-menu.png`) })
      await page.keyboard.press('Escape')
      await waitFor(menuOpen, (o) => !o, '文件右键菜单关闭')

      // —— 检查点 2：「新建」下拉里的「上传文件」「上传文件夹」——
      // 下拉里只剩「文件夹」不会变空，下拉本体应保留；万一实现整体隐藏了，也断言它不存在
      const trigger = await page.$('button[title="新建"]')
      if (!trigger) {
        hit(T(hidden ? 'R2 远程：「新建」下拉整体隐藏' : 'L2 本机：「新建」下拉还在'), hidden, '找不到按钮「新建」')
      } else {
        await trigger.click()
        await waitFor(dropdownTexts, (t) => hasExact(t, '文件夹'), '「新建」下拉打开')
        const newMenu = await dropdownTexts()
        hit(T('「新建」下拉的「文件夹」保留'), hasExact(newMenu, '文件夹'), newMenu.join(' | '))
        hit(
          T(
            hidden
              ? 'R2 远程：「新建」下拉没有「上传文件」「上传文件夹」'
              : 'L2 本机：「新建」下拉有「上传文件」「上传文件夹」',
          ),
          hidden ? !hasExact(newMenu, '上传文件') && !hasExact(newMenu, '上传文件夹') : hasExact(newMenu, '上传文件') && hasExact(newMenu, '上传文件夹'),
          newMenu.join(' | '),
        )
        await page.screenshot({ path: tmpShot(`remote-${tag}-new-menu.png`) })
        // 点空白处收起下拉（Dropdown 靠 onClickOutside 关闭）
        await page.mouse.click(700, 600)
        await waitFor(dropdownTexts, (t) => t.length === 0, '「新建」下拉收起')
      }

      // —— 检查点 3：图片页右键菜单的「下载到…」——
      await sideButton('图片')
      await page.waitForFunction(() => document.querySelectorAll('.gallery-month .gallery-cell').length > 0, {
        timeout: 20000,
      })
      await page.click('.gallery-month .gallery-cell', { button: 'right' })
      await waitFor(menuTexts, (t) => hasExact(t, '下载'), '图片页右键菜单打开')
      const galleryMenu = await menuTexts()
      hit(
        T(hidden ? 'R3 远程：图片页右键菜单没有「下载到…」' : 'L3 本机：图片页右键菜单有「下载到…」'),
        hidden ? !hasExact(galleryMenu, '下载到…') : hasExact(galleryMenu, '下载到…'),
        galleryMenu.join(' | '),
      )
      hit(T('图片页右键菜单的「下载」（流式下发）保留'), hasExact(galleryMenu, '下载'), galleryMenu.join(' | '))
      await page.screenshot({ path: tmpShot(`remote-${tag}-gallery-menu.png`) })
      await page.keyboard.press('Escape')
      await waitFor(menuOpen, (o) => !o, '图片页右键菜单关闭')

      // —— 检查点 4：同步任务编辑器的「选择」按钮（路径输入框保留）——
      await sideButton('同步')
      await page.waitForFunction(
        () =>
          [...document.querySelectorAll('button')].some(
            (b) => b.textContent.replace(/\s+/g, ' ').trim() === '新建同步任务',
          ),
        { timeout: 20000 },
      )
      await page.evaluate(() => {
        const btn = [...document.querySelectorAll('button')].find(
          (b) => b.textContent.replace(/\s+/g, ' ').trim() === '新建同步任务',
        )
        btn.click()
      })
      await page.waitForFunction(
        () => [...document.querySelectorAll('h2')].some((h) => h.textContent.trim() === '新建同步任务'),
        { timeout: 20000 },
      )
      const editor = await page.evaluate(() => {
        const rowOf = (el) => [...el.parentElement.querySelectorAll('button')].map((b) => b.textContent.replace(/\s+/g, ' ').trim())
        const local = [...document.querySelectorAll('input')].find((i) => i.placeholder === 'D:\\data')
        const cloud = [...document.querySelectorAll('input')].find((i) => i.placeholder === '/备份')
        return {
          localInput: !!local,
          localButtons: local ? rowOf(local) : null,
          cloudInput: !!cloud,
          cloudButtons: cloud ? rowOf(cloud) : null,
        }
      })
      hit(T('同步编辑器：本地文件夹路径输入框保留（可手输）'), editor.localInput, JSON.stringify(editor))
      hit(T('同步编辑器：云端文件夹「浏览」按钮保留（云端选择器不是本机能力）'), editor.cloudInput && editor.cloudButtons?.includes('浏览'), JSON.stringify(editor.cloudButtons))
      hit(
        T(hidden ? 'R4 远程：没有「选择」本机文件夹的按钮' : 'L4 本机：「选择」本机文件夹的按钮在'),
        editor.localButtons != null &&
          (hidden ? editor.localButtons.every((t) => t !== '选择') : editor.localButtons.includes('选择')),
        JSON.stringify(editor.localButtons),
      )
      await page.screenshot({ path: tmpShot(`remote-${tag}-sync-editor.png`) })

      hit(T('页面没有控制台报错'), consoleErrors.length === 0, consoleErrors.join(' | '))
    } catch (e) {
      hit(T('脚本执行中断'), false, String(e).slice(0, 300))
      await page.screenshot({ path: tmpShot(`remote-${tag}-error.png`) }).catch(() => {})
    }
  })
}

// 入口：远程侧（必须设置 CIRRUS_VERIFY_REMOTE_BASE 才跑）+ 本机侧（回归保护）。
// 未设置远程地址时整节跳过，返回零计数——主脚本照常接线、不需要条件判断。
export async function remoteSection({ browser, check, errors }) {
  if (!REMOTE_BASE) {
    console.log('—— 回归：远程会话隐藏本机入口 —— 跳过（未设置 CIRRUS_VERIFY_REMOTE_BASE）')
    return { total: 0, failed: 0 }
  }
  console.log('—— 回归：远程会话隐藏本机入口 ——')
  let total = 0
  let failed = 0
  const hit = (name, ok, detail = '') => {
    total += 1
    if (!ok) failed += 1
    check(name, ok, detail)
  }
  await entriesScenario(browser, hit, errors, '远程', REMOTE_BASE, 'hidden')
  await entriesScenario(browser, hit, errors, '本机', BASE, 'shown')
  console.log(`小计 ${total} 项，失败 ${failed} 项`)
  return { total, failed }
}
