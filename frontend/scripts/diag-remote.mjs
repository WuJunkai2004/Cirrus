// 一次性诊断：主服务「远程访问」的全链路。自包含——用独立的临时配置起一个回环模式的实例
// （无托盘、不打开窗口、不碰 13900 与真实配置），对它做接口级 + 真实浏览器两级验证，结束时只杀
// 自己起的那个进程。改 guard.rs / remote.rs / api/remote.rs 后跑一遍：
//
//   npm --prefix frontend run build            // 实例要用当前的前端产物（debug 构建运行时读 dist）
//   cargo build -p cirrus                      // 测的是 target/debug/cirrus.exe（与用户的 exe 同一个文件：
//                                              //   先 taskkill //IM cirrus.exe //F 再构建，测完重新启动它）
//   node frontend/scripts/diag-remote.mjs
//
// 覆盖：本机直连不受影响；未开启时非本机请求一律连接重置；设置校验；开启后白名单域名 + Basic
// 访问密码（用户名随意）；远程会话禁用本机桌面接口；跨站写保护；经「穿透」（Host 原样透传的
// 反向代理）与 nginx 默认形态（Host 被改写）两种代理的浏览器表现；SSE 与 PWA 清单；错密码限速；
// 关闭后恢复重置；设置落盘在重启后仍在。
//
// **只打回环地址，不弹任何系统窗口。** 实例始终绑 127.0.0.1：直接监听公网那一段（按对端 IP 重置）
// 在开发机上验证会弹 Windows 防火墙提示，由 guard.rs / remote.rs 的脱网单测覆盖，这里不碰。
// 两个本地代理只监听回环：13925 模拟 frp / cloudflared（Host 原样透传），13926 模拟 nginx 默认
// （Host 改写成上游地址并带转发头）。
import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs'
import { writeFile } from 'node:fs/promises'
import http from 'node:http'
import net from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import puppeteer from 'puppeteer-core'

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..')
const EXE = join(REPO, 'target', 'debug', process.platform === 'win32' ? 'cirrus.exe' : 'cirrus')
const PORT = Number(process.env.CIRRUS_DIAG_PORT ?? 13921)
const API = `http://127.0.0.1:${PORT}`
const TUNNEL_PORT = PORT + 4
const NGINX_DEFAULT_PORT = PORT + 5
const PASSWORD = 'diag-secret'
const HOST = 'cirrus.example.com'
const CHROME_PATHS = [
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
]
const SHOTS = process.env.CIRRUS_SHOT_DIR ?? join(tmpdir(), 'cirrus-diag-remote')
const takeShots = Boolean(process.env.CIRRUS_SHOT_DIR)

let total = 0
let failed = 0
function check(name, ok, detail = '') {
  total++
  if (!ok) failed++
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  — ' + detail : ''}`)
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

/** 端口是否空闲（空闲才能起实例：被占时实例会自己顺延端口，脚本就跟丢了）。 */
function portFree(port) {
  return new Promise((resolveFree) => {
    const probe = net.createServer()
    probe.once('error', () => resolveFree(false))
    probe.listen(port, '127.0.0.1', () => probe.close(() => resolveFree(true)))
  })
}

/** 等实例的 /api/system/info 应答本机请求。 */
async function waitInstance(timeoutMs = 30000) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    const r = await raw('GET', '/api/system/info').catch(() => null)
    if (r && !r.reset && r.status === 200) return true
    await sleep(300)
  }
  return false
}

/**
 * 直接发一个 HTTP/1.1 请求（可以伪造 Host 等浏览器不许改的头）。
 * 返回 `{ reset: true }` 表示连接被重置、没拿到任何 HTTP 响应。
 */
function raw(method, path, { headers = {}, body } = {}) {
  return new Promise((resolveRaw) => {
    const req = http.request(
      { host: '127.0.0.1', port: PORT, method, path, headers, agent: false },
      (res) => {
        let text = ''
        res.setEncoding('utf8')
        res.on('data', (c) => (text += c))
        res.on('end', () =>
          resolveRaw({ reset: false, status: res.statusCode, headers: res.headers, text }),
        )
      },
    )
    req.on('error', (e) => resolveRaw({ reset: e.code === 'ECONNRESET', error: e.code }))
    if (body !== undefined) req.write(body)
    req.end()
  })
}

/** 裸 socket 发一个 HTTP/1.0 请求（Node 的 http 客户端只会说 1.1）。 */
function raw10(path) {
  return new Promise((resolveRaw) => {
    const socket = net.connect({ host: '127.0.0.1', port: PORT })
    let got = ''
    socket.on('connect', () =>
      socket.write(`GET ${path} HTTP/1.0\r\nHost: 127.0.0.1:${PORT}\r\n\r\n`),
    )
    socket.on('data', (c) => (got += c))
    socket.on('error', (e) => resolveRaw({ reset: e.code === 'ECONNRESET', error: e.code }))
    socket.on('close', () => resolveRaw({ reset: got === '', got: got.slice(0, 40) }))
    setTimeout(() => {
      socket.destroy()
      resolveRaw({ reset: got === '', got: got.slice(0, 40) })
    }, 8000).unref()
  })
}

const json = (method, path, value, headers = {}) =>
  raw(method, path, {
    headers: { 'content-type': 'application/json', ...headers },
    body: value === undefined ? undefined : JSON.stringify(value),
  })
const asBasic = (password, username = 'x') => ({
  authorization: 'Basic ' + Buffer.from(`${username}:${password}`, 'utf8').toString('base64'),
})
const withHost = { host: HOST }

/** 起一个把请求转给实例的本地反向代理；`rewrite` 覆写请求头（Host 等）。 */
function proxy(port, rewrite) {
  return new Promise((resolveProxy) => {
    const server = http.createServer((req, res) => {
      const headers = { ...req.headers, ...rewrite }
      const upstream = http.request(
        { host: '127.0.0.1', port: PORT, method: req.method, path: req.url, headers },
        (up) => {
          res.writeHead(up.statusCode, up.statusMessage, up.headers)
          up.pipe(res)
        },
      )
      upstream.on('error', () => res.destroy())
      req.pipe(upstream)
    })
    server.listen(port, '127.0.0.1', () => resolveProxy(server))
  })
}

/** 记录响应与控制台报错的页面。 */
async function observedPage(browser) {
  const page = await browser.newPage()
  const seen = []
  const errors = []
  page.on('response', (r) => {
    const h = r.headers()
    // 「远程密码的 401」带 WWW-Authenticate；没登录 139 时云盘接口自己也会回 401，那是业务状态
    seen.push({
      url: r.url(),
      status: r.status(),
      challenge: /basic/i.test(h['www-authenticate'] ?? ''),
    })
  })
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()))
  page.on('pageerror', (e) => errors.push('pageerror: ' + String(e)))
  page.state = { seen, errors }
  return page
}

async function apiChecks() {
  console.log('—— 接口级 ——')
  let r = await raw('GET', '/api/system/info')
  check('本机直连 GET /api/system/info → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/')
  check('本机直连打开首页 → 200', !r.reset && r.status === 200, String(r.status))
  r = await json('GET', '/api/system/remote')
  check(
    '初始远程访问全关',
    !r.reset && r.text.includes('"enabled":false') && r.text.includes('"password_set":false'),
    r.text.slice(0, 80),
  )

  console.log('—— 未开启：非本机请求一律重置 ——')
  for (const [name, headers] of [
    ['伪造 Host', { host: 'evil.example' }],
    ['转发头 X-Forwarded-For', { 'x-forwarded-for': '203.0.113.9' }],
    ['转发头 Via', { via: '1.1 proxy' }],
  ]) {
    r = await raw('GET', '/api/system/info', { headers })
    check(`未开启 + ${name} → 连接重置`, r.reset, r.reset ? '' : `状态 ${r.status}`)
  }
  r = await raw10('/api/system/info')
  check('未开启 + HTTP/1.0 → 连接重置', r.reset, r.reset ? '' : `拿到 ${r.got}`)

  console.log('—— 设置校验（都不该改动任何状态）——')
  const cases = [
    ['未带密码、之前也没设过', { enabled: true, listen: 'loopback', allowed_ips: [], allowed_hosts: [HOST] }],
    ['非法 IP', { enabled: true, listen: 'loopback', allowed_ips: ['999.1.1.1'], allowed_hosts: [], password: PASSWORD }],
    ['带端口的域名', { enabled: true, listen: 'loopback', allowed_ips: [], allowed_hosts: [`${HOST}:13900`], password: PASSWORD }],
    ['带 scheme 的域名', { enabled: true, listen: 'loopback', allowed_ips: [], allowed_hosts: [`https://${HOST}`], password: PASSWORD }],
    ['listen 取值非法', { enabled: true, listen: 'all', allowed_ips: [], allowed_hosts: [HOST], password: PASSWORD }],
    ['公网监听但两个白名单都空', { enabled: true, listen: 'public', allowed_ips: [], allowed_hosts: [], password: PASSWORD }],
  ]
  for (const [name, value] of cases) {
    r = await json('PUT', '/api/system/remote', value)
    check(`${name} → 400`, !r.reset && r.status === 400, String(r.status))
  }
  r = await json('GET', '/api/system/remote')
  check(
    '校验失败后设置没变（仍全关、仍无密码）',
    r.text.includes('"enabled":false') && r.text.includes('"password_set":false'),
    r.text.slice(0, 80),
  )
  // 公网监听 + 空白名单被拒在上一步；真正的公网换绑会弹防火墙提示，这里不触发

  console.log('—— 开启：仅本机监听 + 域名 + 网段 + 密码 ——')
  r = await json('PUT', '/api/system/remote', {
    enabled: true,
    listen: 'loopback',
    allowed_ips: ['203.0.113.0/24', '2001:db8::/32'],
    allowed_hosts: ['Cirrus.Example.com'],
    password: PASSWORD,
  })
  check('PUT 开启 → 200', !r.reset && r.status === 200, String(r.status))
  r = await json('GET', '/api/system/remote')
  check(
    '回读：域名转小写、网段原样、password_set 为真',
    r.text.includes(`"${HOST}"`) && r.text.includes('203.0.113.0/24') && r.text.includes('"password_set":true'),
    r.text.slice(0, 140),
  )

  console.log('—— 开启后：本机不受影响，远程要密码 ——')
  r = await raw('GET', '/api/system/info')
  check('本机直连仍不要密码 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: withHost })
  check(
    '白名单域名、无凭据 → 401 + WWW-Authenticate: Basic',
    !r.reset && r.status === 401 && /basic/i.test(r.headers['www-authenticate'] ?? ''),
    `${r.status} ${r.headers['www-authenticate'] ?? ''}`,
  )
  r = await json('GET', '/api/system/info', undefined, { ...withHost, ...asBasic(PASSWORD, '用户名随意') })
  check('UTF-8 用户名随意 + 正确密码 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic(PASSWORD, '') } })
  check('空用户名 + 正确密码 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/', { headers: { ...withHost, ...asBasic(PASSWORD) } })
  check('白名单域名 + 密码，打开首页 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic('wrong-once') } })
  check('白名单域名 + 错密码 → 401', !r.reset && r.status === 401, String(r.status))
  r = await raw('GET', '/manifest.webmanifest', { headers: withHost })
  check('PWA 清单免密码 → 200', !r.reset && r.status === 200, String(r.status))
  for (const [name, path, body] of [
    ['/api/system/open', '/api/system/open', '{}'],
    ['/api/downloads/local', '/api/downloads/local', '{"paths":["/a"],"local_dir":"C:/tmp"}'],
    ['/api/dialog/pick', '/api/dialog/pick', '{"kind":"folder"}'],
    ['/api/upload/local', '/api/upload/local', '{}'],
  ]) {
    r = await raw('POST', path, {
      headers: { ...withHost, ...asBasic(PASSWORD), 'content-type': 'application/json' },
      body,
    })
    check(
      `远程 POST ${name} → 403 local_only`,
      !r.reset && r.status === 403 && r.text.includes('local_only'),
      `${r.status} ${r.text.slice(0, 50)}`,
    )
  }
  r = await raw('GET', '/api/system/info', { headers: { host: 'other.example', ...asBasic(PASSWORD) } })
  check('域名不在白名单（即使带正确密码）→ 连接重置', r.reset, r.reset ? '' : `状态 ${r.status}`)
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, 'x-forwarded-for': '203.0.113.9' } })
  check('转发头 + 白名单域名、无凭据 → 401（转发头不算本机）', !r.reset && r.status === 401, String(r.status))
  r = await raw('GET', '/api/system/info', {
    headers: { ...withHost, 'x-forwarded-for': '203.0.113.9', ...asBasic(PASSWORD) },
  })
  check('转发头 + 白名单域名、带凭据 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: { 'x-real-ip': '198.51.100.4' } })
  check('转发头 + 本机 Host、127.0.0.1 不在域名白名单 → 连接重置', r.reset, r.reset ? '' : `状态 ${r.status}`)
  r = await raw10('/api/system/info')
  check('HTTP/1.0 + 本机 Host（开启后也不算本机）→ 连接重置', r.reset, r.reset ? '' : `拿到 ${r.got}`)
  r = await json('PUT', '/api/system/remote', { enabled: false }, { ...withHost, ...asBasic(PASSWORD), origin: 'https://evil.example' })
  check('远程 + 异源 Origin 的写请求 → 403', !r.reset && r.status === 403, String(r.status))
}

async function browserChecks(browser) {
  console.log('—— 浏览器（无头 Chrome）——')
  let localErrors = []
  {
    const page = await observedPage(browser)
    const resp = await page.goto(`${API}/`, { waitUntil: 'networkidle2', timeout: 45000 })
    check('本机直连打开首页 → 200，不需要密码', resp?.status() === 200, String(resp?.status()))
    localErrors = page.state.errors
    const challenged = page.state.seen.filter((s) => s.challenge)
    check('本机会话没有任何「远程密码的 401」', challenged.length === 0, JSON.stringify(challenged.slice(0, 2)))
    await page.close()
  }
  {
    const page = await browser.newPage()
    let err
    try {
      await page.goto(`http://127.0.0.1:${TUNNEL_PORT}/`, { waitUntil: 'domcontentloaded', timeout: 20000 })
    } catch (e) {
      err = e
    }
    // 没有 authenticate 处理器时无头 Chrome 会取消认证弹窗；真实浏览器里是弹出密码框
    check(
      '经穿透、无凭据 → 要求认证',
      !!err && /ERR_INVALID_AUTH_CREDENTIALS/.test(String(err)),
      err ? String(err).slice(0, 80) : '页面竟然打开了',
    )
    await page.close()
  }
  {
    const page = await observedPage(browser)
    page.authenticate({ username: 'x', password: 'wrong-password' })
    const resp = await page
      .goto(`http://127.0.0.1:${TUNNEL_PORT}/`, { waitUntil: 'domcontentloaded', timeout: 20000 })
      .catch((e) => ({ status: () => String(e).slice(0, 60) }))
    check('经穿透、错密码 → 401', resp?.status() === 401, String(resp?.status()))
    await page.close()
  }
  {
    const page = await observedPage(browser)
    page.authenticate({ username: '', password: PASSWORD })
    const resp = await page.goto(`http://127.0.0.1:${TUNNEL_PORT}/`, { waitUntil: 'networkidle2', timeout: 45000 })
    check('经穿透、正确密码打开首页 → 200', resp?.status() === 200, String(resp?.status()))
    const shell = await page
      .waitForFunction(() => !!document.querySelector('aside'), { timeout: 15000 })
      .then(() => true, () => false)
    check('应用外壳已渲染', shell)
    await sleep(1500)
    const { seen, errors } = page.state
    const sse = seen.filter((s) => s.url.includes('/api/events'))
    check(
      'SSE /api/events 连上（200）',
      sse.length > 0 && sse.every((s) => s.status === 200),
      JSON.stringify(sse.map((s) => s.status).slice(0, 2)),
    )
    const challenged = seen.filter((s) => s.challenge)
    check('页面加载过程中没有「远程密码的 401」（凭据跟着每个请求走）', challenged.length === 0, JSON.stringify(challenged.slice(0, 3)))
    const manifest = seen.find((s) => s.url.endsWith('/manifest.webmanifest'))
    check('PWA 清单 → 200', manifest?.status === 200, String(manifest?.status))
    check('控制台没有「清单抓取失败」', !errors.some((e) => /Manifest/i.test(e)))
    const extra = errors.filter((e) => !localErrors.includes(e))
    check('控制台报错不多于本机会话', extra.length === 0, extra.slice(0, 2).join(' | ').slice(0, 160))
    if (takeShots) await page.screenshot({ path: join(SHOTS, 'remote-session.png') })
    const result = await page.evaluate(async () => {
      const post = (u) =>
        fetch(u, { method: 'POST', headers: { 'content-type': 'application/json' }, body: '{}' })
      const x = await post('/api/system/open')
      const noCreds = {}
      for (const p of ['/pwa-192x192.png', '/sw.js']) {
        noCreds[p] = (await fetch(p, { credentials: 'omit', cache: 'no-store' })).status
      }
      return { open: [x.status, await x.text()], noCreds }
    })
    check(
      '页面里 POST /api/system/open → 403 local_only',
      result.open[0] === 403 && result.open[1].includes('local_only'),
      String(result.open[0]),
    )
    check(
      '图标免密码（200）、Service Worker 脚本仍要密码（401）',
      result.noCreds['/pwa-192x192.png'] === 200 && result.noCreds['/sw.js'] === 401,
      JSON.stringify(result.noCreds),
    )
    await page.close()
  }
  {
    const page = await browser.newPage()
    let err
    try {
      await page.goto(`http://127.0.0.1:${NGINX_DEFAULT_PORT}/`, { waitUntil: 'domcontentloaded', timeout: 20000 })
    } catch (e) {
      err = e
    }
    // 实例对上游连接发的是 RST；经代理转发后浏览器看到的是空响应（直连时 curl 的退出码是 56）
    check(
      'nginx 默认形态（Host 被改写 + 转发头）→ 拿不到任何内容',
      !!err && /ERR_CONNECTION_RESET|ERR_EMPTY_RESPONSE|ERR_CONNECTION_CLOSED/.test(String(err)),
      err ? String(err).slice(0, 80) : '页面竟然打开了',
    )
    await page.close()
  }
}

async function lockoutAndDisable() {
  console.log('—— 限速 / 关闭 / 落盘 ——')
  let statuses = []
  for (let i = 0; i < 12; i++) {
    const r = await raw('GET', '/api/system/info', {
      headers: { ...withHost, ...asBasic(`brute-${i}`) },
    })
    statuses.push(r.reset ? 'RST' : r.status)
  }
  check(
    '错密码连续失败：先 401、满 10 次后 429',
    statuses.at(-1) === 429 && statuses.includes(401) && statuses.indexOf(429) > statuses.indexOf(401),
    statuses.join(' '),
  )
  let r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic(PASSWORD) } })
  check('封禁期间正确密码也 → 429', !r.reset && r.status === 429, String(r.status))
  r = await raw('GET', '/api/system/info')
  check('封禁不影响本机直连 → 200', !r.reset && r.status === 200, String(r.status))
  r = await json('PUT', '/api/system/remote', { enabled: false, listen: 'loopback', allowed_ips: [], allowed_hosts: [] })
  check('本机关闭远程访问 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic(PASSWORD) } })
  check('关闭后白名单域名 + 正确密码 → 连接重置', r.reset, r.reset ? '' : `状态 ${r.status}`)
}

// ---------- 主流程 ----------

if (!existsSync(EXE)) {
  console.error(`找不到 ${EXE}，先 cargo build -p cirrus`)
  process.exit(2)
}
const chrome = process.env.CHROME_PATH ?? CHROME_PATHS.find((p) => existsSync(p))
if (!chrome) {
  console.error('未找到 Chrome/Edge，请设置 CHROME_PATH 环境变量')
  process.exit(2)
}
for (const port of [PORT, TUNNEL_PORT, NGINX_DEFAULT_PORT]) {
  if (!(await portFree(port))) {
    console.error(`端口 ${port} 被占用，换个端口：CIRRUS_DIAG_PORT=<空闲端口>`)
    process.exit(2)
  }
}

if (takeShots) mkdirSync(SHOTS, { recursive: true })

// 实例的配置与缓存都落在系统临时目录下，跑完删除
const tmp = mkdtempSync(join(tmpdir(), 'cirrus-diag-remote-'))
const configDir = join(tmp, 'config')
const cacheDir = join(tmp, 'cache')
mkdirSync(configDir)
mkdirSync(cacheDir)
await writeFile(
  join(configDir, 'config.toml'),
  `port = ${PORT}\nauto_open = false\nautostart = false\n`,
)

/** 起实例；返回 { child, pid }。stdout / stderr 全丢：顺带验证控制台管道断开不会拖垮请求。 */
function startInstance() {
  const child = spawn(EXE, ['--hidden'], {
    env: {
      ...process.env,
      CIRRUS_CONFIG_DIR: configDir,
      CIRRUS_CACHE_DIR: cacheDir,
      CIRRUS_NO_TRAY: '1',
    },
    stdio: 'ignore',
    windowsHide: true,
  })
  return { child, pid: child.pid }
}

/** 只杀自己起的那个进程（绝不按映像名杀：用户的实例也叫 cirrus.exe）。 */
function stopInstance({ child, pid }) {
  if (!child.killed && child.exitCode === null) {
    if (process.platform === 'win32') spawn('taskkill', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore' })
    else child.kill()
  }
}

let instance = startInstance()
let browser = null
let tunnel = null
let nginxDefault = null
try {
  check('临时实例起来并应答本机请求', await waitInstance())
  await apiChecks()
  tunnel = await proxy(TUNNEL_PORT, { host: HOST })
  nginxDefault = await proxy(NGINX_DEFAULT_PORT, { host: `127.0.0.1:${PORT}`, 'x-forwarded-for': '203.0.113.9' })
  browser = await puppeteer.launch({ executablePath: chrome, headless: true })
  await browserChecks(browser)
  await lockoutAndDisable()
  // 重启后设置仍在：开启（已有密码）→ 重启 → 回读一致
  let r = await json('PUT', '/api/system/remote', { enabled: true, listen: 'loopback', allowed_ips: [], allowed_hosts: [HOST] })
  check('再次开启（已有密码，不再提供）→ 200', !r.reset && r.status === 200, String(r.status))
  stopInstance(instance)
  await sleep(800)
  instance = startInstance()
  check('实例重启后应答', await waitInstance())
  r = await json('GET', '/api/system/remote')
  check(
    '重启后设置仍在：开启、域名在白名单、密码已设置',
    r.text.includes('"enabled":true') && r.text.includes(`"${HOST}"`) && r.text.includes('"password_set":true'),
    r.text.slice(0, 120),
  )
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic(PASSWORD) } })
  check('重启后白名单域名 + 密码 → 200（限速表随重启清空）', !r.reset && r.status === 200, String(r.status))
} finally {
  if (browser) await browser.close()
  if (tunnel) tunnel.close()
  if (nginxDefault) nginxDefault.close()
  stopInstance(instance)
  await sleep(800)
  try {
    rmSync(tmp, { recursive: true, force: true })
  } catch {
    /* Windows 上文件可能还被占着；留在系统临时目录里无害 */
  }
}
console.log(`\n合计 ${total} 项，失败 ${failed} 项`)
process.exit(failed > 0 || total === 0 ? 1 : 0)
