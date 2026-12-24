// 一次性端到端：桌面集成（系统信息 / 日志 / 启动设置与开机自启 / 打开窗口 / 单实例 / 退出）
// 副作用：开启再关闭一次「开机自启」（在启动文件夹里创建再删除一个快捷方式）；最后让服务退出。
// 结束后调试服务是停掉的，需要重新启动它（主智能体负责）。
// 前置：调试服务以 target/debug/cirrus.exe 运行在 13900 且已登录；最后一步会把它停掉，所以放在所有验收之后跑。
import { existsSync, readFileSync } from 'node:fs'
import { spawn, execFileSync } from 'node:child_process'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const EXE =
  process.env.CIRRUS_EXE ??
  new URL('../../target/debug/cirrus.exe', import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, '$1')
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const results = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}
const api = async (method, path, body) => {
  const res = await fetch(API + path, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(15_000),
  })
  let json = null
  try {
    json = await res.json()
  } catch {
    /* 非 JSON */
  }
  return { status: res.status, json }
}
const cirrusCount = () =>
  (execFileSync('tasklist', ['/FI', 'IMAGENAME eq cirrus.exe'], { encoding: 'utf8' }).match(/cirrus\.exe/gi) ?? [])
    .length
/** 用 PowerShell 读 .lnk 的目标与参数 */
const readLnk = (path) =>
  JSON.parse(
    execFileSync(
      'powershell',
      [
        '-NoProfile',
        '-Command',
        `$p='${path.replace(/'/g, "''")}'; if (Test-Path -LiteralPath $p) { $s=(New-Object -ComObject WScript.Shell).CreateShortcut($p); @{exists=$true; target=$s.TargetPath; args=$s.Arguments} | ConvertTo-Json -Compress } else { @{exists=$false} | ConvertTo-Json -Compress }`,
      ],
      { encoding: 'utf8' }
    )
  )

const startupLnk = `${process.env.APPDATA}\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\Cirrus.lnk`

console.log('[A 系统信息]')
const info = (await api('GET', '/api/system/info')).json
check(
  'info 契约字段齐全',
  typeof info?.tray === 'boolean' && typeof info.app_installed === 'boolean' && 'log_path' in info,
  JSON.stringify({ tray: info?.tray, app_installed: info?.app_installed, log_path: info?.log_path })
)
check('托盘图标已创建', info?.tray === true)
check('已检测到安装的 PWA', info?.app_installed === true)

console.log('\n[B 日志]')
if (info?.log_path && existsSync(info.log_path)) {
  const text = readFileSync(info.log_path, 'utf8')
  check('日志文件有内容', text.trim().length > 0, `${text.split('\n').length} 行`)
  check('日志里没有凭据', !/authorization=|Bearer\s+[A-Za-z0-9]|refresh_token=/i.test(text))
} else {
  check('日志文件存在', false, String(info?.log_path))
}

console.log('\n[C 启动设置 / 开机自启]')
const before = (await api('GET', '/api/system/settings')).json
check(
  '读取启动设置',
  typeof before?.auto_open === 'boolean' && typeof before?.autostart === 'boolean',
  JSON.stringify(before)
)
try {
  const on = await api('POST', '/api/system/settings', { auto_open: before.auto_open, autostart: true })
  const lnk = readLnk(startupLnk)
  check(
    '开启开机自启 → 启动文件夹里出现快捷方式（目标 = cirrus.exe，参数 --hidden）',
    on.status === 200 && lnk.exists && /cirrus\.exe$/i.test(lnk.target ?? '') && /--hidden/.test(lnk.args ?? ''),
    `${on.status} ${JSON.stringify(lnk)}`
  )
  const off = await api('POST', '/api/system/settings', { auto_open: before.auto_open, autostart: false })
  check('关闭开机自启 → 快捷方式消失', off.status === 200 && !readLnk(startupLnk).exists)
} finally {
  // 无论成败都恢复原设置
  await api('POST', '/api/system/settings', { auto_open: before.auto_open, autostart: before.autostart })
  if (before?.autostart !== true && readLnk(startupLnk).exists) check('清理：启动项已移除', false)
}

console.log('\n[D 打开窗口]')
const open = await api('POST', '/api/system/open')
check(
  '打开窗口返回方式',
  open.status === 200 && open.json?.ok === true && ['app', 'browser'].includes(open.json?.mode),
  JSON.stringify(open.json)
)
check('已安装 PWA 时走应用', open.json?.mode === 'app', JSON.stringify(open.json))

console.log('\n[E 单实例]')
const n0 = cirrusCount()
check('运行前只有一个 cirrus.exe', n0 === 1, `${n0} 个`)
const second = spawn(EXE, [], { stdio: 'ignore' })
const exited = await new Promise((resolve) => {
  const timer = setTimeout(() => resolve('timeout'), 15_000)
  second.on('exit', (code) => {
    clearTimeout(timer)
    resolve(code)
  })
})
await sleep(1500)
check('第二个实例很快自行退出', exited !== 'timeout', `退出码 ${exited}`)
const n1 = cirrusCount()
check('退出后仍只有一个 cirrus.exe（没有起第二个服务）', n1 === 1, `${n1} 个`)
check('原服务仍在响应', (await api('GET', '/api/system/info')).status === 200)

console.log('\n[F 退出]')
const quit = spawn(EXE, ['--quit'], { stdio: 'ignore' })
const quitExit = await new Promise((resolve) => {
  const timer = setTimeout(() => resolve('timeout'), 15_000)
  quit.on('exit', (code) => {
    clearTimeout(timer)
    resolve(code)
  })
})
const gone = await (async () => {
  for (let i = 0; i < 20; i++) {
    await sleep(500)
    if (cirrusCount() === 0) return true
  }
  return false
})()
check('--quit 让运行中的实例退出', quitExit !== 'timeout' && gone, `退出码 ${quitExit}，剩余进程 ${cirrusCount()}`)
let dead = false
try {
  await fetch(API + '/api/system/info', { signal: AbortSignal.timeout(3000) })
} catch {
  dead = true
}
check('退出后端口已释放', dead)

const failed = results.filter((x) => !x).length
console.log(`\n合计 ${results.length} 项，失败 ${failed} 项`)
process.exit(failed ? 1 : 0)
