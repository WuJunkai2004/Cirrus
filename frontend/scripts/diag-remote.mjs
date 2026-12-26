// 一次性诊断：主服务「远程访问」的全链路，连同挂在主服务 `/dav` 路径下的 WebDAV（WebDAV 没有
// 独立监听、没有独立端口）。自包含——用独立的临时配置起一个回环模式的实例（无托盘、不打开
// 窗口、不碰 13900 与真实配置），对它做接口级 + 真实浏览器两级验证，结束时只杀自己起的那个
// 进程。改 guard.rs / remote.rs / api/remote.rs / webdav/ 后跑一遍：
//
//   npm --prefix frontend run build            // 实例要用当前的前端产物（debug 构建运行时读 dist）
//   cargo build -p cirrus                      // 测的是 target/debug/cirrus.exe（与用户的 exe 同一个文件：
//                                              //   先 taskkill //IM cirrus.exe //F 再构建，测完重新启动它）
//   node frontend/scripts/diag-remote.mjs
//
// 覆盖：本机直连不受影响；未开启时非本机请求一律连接重置；设置校验（开启先密码后白名单、
// 请求体多带 listen 字段被忽略）；开启后白名单域名 + Basic 访问密码（固定用户名 admin）；远程会话
// 禁用本机桌面接口；跨站写保护；经「穿透」（Host 原样透传的反向代理）与 nginx 默认形态
// （Host 被改写）两种代理的表现；SSE 与 PWA 清单；错密码限速；关闭后恢复重置；设置落盘在
// 重启后仍在。/dav 一段：未开启时到不了 /dav；开启后 OPTIONS 免凭据、进 /dav 只认 WebDAV
// 账号密码（主服务访问密码对它无效）、爬出前缀的路径 4xx、服务关闭时 404 空体。账号会话一段：
// 有 web 的账号过认证（session.kind=account、root / permissions 正确）、错密码与没有 web 的
// 账号 401、主人凭据（admin + 访问密码）照常登录、账号名 admin 保留（新建 / 改名 400）、根文件夹
// 限定（out_of_scope）、权限限定（forbidden：mkdir 归上传、删除类与回收站归删除，回收站另要根为 /）、
// 离线实例上只上传账号的上传判不了同名就不放行（fail closed）、管理 / 同步 / 登出接口一律 403、
// 传输列表只含账号自己的任务。这个实例没有 139 凭据，所以 /dav 与账号会话
// 里「过权限检查」的请求只测到业务层为止（401）；临时账号经主人身份（本机直连）的管理接口建删，
// 不碰任何真实账号。「同名 → 403、不同名 → 放行」要真实账号，见 diag-delete-perm.mjs。
//
// **只打回环地址，不弹任何系统窗口。** 实例以 CIRRUS_NO_PUBLIC_LISTEN=1 启动：远程访问开启时
// 主服务本会在线换绑到 0.0.0.0，开发机首次监听非回环地址会弹 Windows 防火墙提示，这个钩子强制
// 主服务始终只绑 127.0.0.1，脚本才得以在回环上模拟远程访问；实例是否真的没绑公网另有 netstat
// 断言盯着。两个本地代理只监听回环：13925 模拟 frp / cloudflared（Host 原样透传），13926 模拟
// nginx 默认（Host 改写成上游地址并带转发头）。
import { execSync, spawn } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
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
// /dav 一段用的临时 WebDAV 账号（结束时删掉）
const DAV_USER = 'diag-dav'
const DAV_PASS = 'diag-dav-pass'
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
const skipped = []
function check(name, ok, detail = '') {
  total++
  if (!ok) failed++
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  — ' + detail : ''}`)
}
/** 真机上没法构造的前提（如非 Windows 没有 netstat -ano）：记为跳过 */
function skip(name, reason) {
  skipped.push(name)
  console.log(`SKIP  ${name}  ${reason}`)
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
 * `port` 缺省打实例本身；经本地代理的用例传 TUNNEL_PORT / NGINX_DEFAULT_PORT。
 * 返回 `{ reset: true }` 表示连接被重置、没拿到任何 HTTP 响应。
 */
function raw(method, path, { headers = {}, body, port = PORT } = {}) {
  return new Promise((resolveRaw) => {
    const req = http.request({ host: '127.0.0.1', port, method, path, headers, agent: false }, (res) => {
      let text = ''
      res.setEncoding('utf8')
      res.on('data', (c) => (text += c))
      res.on('end', () => resolveRaw({ reset: false, status: res.statusCode, headers: res.headers, text }))
    })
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
    socket.on('connect', () => socket.write(`GET ${path} HTTP/1.0\r\nHost: 127.0.0.1:${PORT}\r\n\r\n`))
    socket.on('data', (c) => (got += c))
    socket.on('error', (e) => resolveRaw({ reset: e.code === 'ECONNRESET', error: e.code }))
    socket.on('close', () => resolveRaw({ reset: got === '', got: got.slice(0, 40) }))
    setTimeout(() => {
      socket.destroy()
      resolveRaw({ reset: got === '', got: got.slice(0, 40) })
    }, 8000).unref()
  })
}

const json = (method, path, value, headers = {}, port = PORT) =>
  raw(method, path, {
    port,
    headers: { 'content-type': 'application/json', ...headers },
    body: value === undefined ? undefined : JSON.stringify(value),
  })
/**
 * 两步上传（与前端 api/uploads.ts 同形态：先登记、再发文件 parts）。
 * 数据请求只落临时盘并返回 task_id；离线实例的云端上传在后台失败，任务本身存在。
 */
async function uploadRaw(remoteDir, extraHeaders, filename) {
  const payload = 'diag upload'
  const begun = await raw('POST', '/api/upload/begin', {
    headers: { 'content-type': 'application/json', ...extraHeaders },
    body: JSON.stringify({
      path: remoteDir,
      force: false,
      files: [{ name: filename, size: Buffer.byteLength(payload) }],
    }),
  })
  if (begun.status !== 200) return begun
  let taskId = null
  try {
    taskId = JSON.parse(begun.text)?.task_id ?? null
  } catch {
    /* 形态问题由断言报告 */
  }
  if (!taskId) return begun
  const boundary = '----cirrusdiagupload'
  const body = Buffer.from(
    `--${boundary}\r\n` +
      `Content-Disposition: form-data; name="files"; filename="${filename}"\r\n` +
      `Content-Type: text/plain\r\n\r\n${payload}\r\n--${boundary}--\r\n`
  )
  return raw('POST', `/api/upload?task=${encodeURIComponent(taskId)}`, {
    headers: {
      'content-type': `multipart/form-data; boundary=${boundary}`,
      'content-length': String(body.length),
      ...extraHeaders,
    },
    body,
  })
}
const asBasic = (password, username = 'x') => ({
  authorization: 'Basic ' + Buffer.from(`${username}:${password}`, 'utf8').toString('base64'),
})
const withHost = { host: HOST }

/**
 * 裸 socket 原样发一段 HTTP/1.1 请求文本，读回全部响应字节。
 * HTTP 客户端（fetch / http.request）会把 `/dav/..` 这样的路径先规范化掉，
 * 要测「爬出前缀的路径」必须原样发出。请求文本里带 `Connection: close`，
 * 服务端答完即收。
 */
function rawText(requestText) {
  return new Promise((resolveRaw) => {
    const socket = net.connect({ host: '127.0.0.1', port: PORT })
    let got = ''
    let done = false
    const finish = (value) => {
      if (done) return
      done = true
      socket.destroy()
      resolveRaw(value)
    }
    socket.on('connect', () => socket.write(requestText))
    socket.on('data', (c) => (got += c))
    socket.on('error', (e) => finish({ reset: e.code === 'ECONNRESET', error: e.code, got }))
    socket.on('close', () => finish({ got }))
    setTimeout(() => finish({ got }), 8000).unref()
  })
}

/** 从响应字节里解析状态行（没有响应返回 0）。 */
const statusOfBytes = (got) => Number(got.match(/^HTTP\/1\.[01] (\d{3})/)?.[1] ?? 0)

/** Windows 上某端口当前的 TCP 监听地址（netstat 的「本地地址」列）。 */
function listeningAddrs(port) {
  const out = execSync('netstat -ano -p tcp', { encoding: 'utf8' })
  return out
    .split('\n')
    .filter((l) => /LISTENING/i.test(l) && new RegExp(`[:.]${port}\\s`).test(l))
    .map((l) => l.trim().split(/\s+/)[1])
}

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
        }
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
    '初始远程访问全关、响应里没有 listen',
    !r.reset &&
      r.text.includes('"enabled":false') &&
      r.text.includes('"password_set":false') &&
      !r.text.includes('"listen"'),
    r.text.slice(0, 80)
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
  // 开启时的校验先密码后白名单：第一个用例白名单非空、没带密码，报密码那条；
  // 第二个带密码、白名单全空，报白名单那条。
  const cases = [
    [
      '开启但没带密码（之前也没设过）→ 400 提示先设密码',
      { enabled: true, allowed_ips: [], allowed_hosts: [HOST] },
      400,
      '允许远程连接需要先设置密码',
    ],
    [
      '开启但两个白名单都空 → 400 提示要有白名单',
      { enabled: true, allowed_ips: [], allowed_hosts: [], password: PASSWORD },
      400,
      '允许远程连接需要至少一项 IP 或域名白名单',
    ],
    ['非法 IP', { enabled: true, allowed_ips: ['999.1.1.1'], allowed_hosts: [], password: PASSWORD }, 400, 'IP'],
    [
      '带端口的域名',
      { enabled: true, allowed_ips: [], allowed_hosts: [`${HOST}:13900`], password: PASSWORD },
      400,
      '主机名',
    ],
    [
      '带 scheme 的域名',
      { enabled: true, allowed_ips: [], allowed_hosts: [`https://${HOST}`], password: PASSWORD },
      400,
      '主机名',
    ],
  ]
  for (const [name, value, wantStatus, wantMessage] of cases) {
    r = await json('POST', '/api/system/remote', value)
    check(
      name,
      !r.reset && r.status === wantStatus && (wantMessage === undefined || r.text.includes(wantMessage)),
      `${r.status} ${r.text.slice(0, 80)}`
    )
  }
  // 两道开关合成一道后，请求体里多出来的旧字段 `listen` 由 serde 忽略：
  // 关闭态下带任何取值都照常保存成功，响应里不再出现这个字段。
  r = await json('POST', '/api/system/remote', { enabled: false, listen: 'all', allowed_ips: [], allowed_hosts: [] })
  check(
    '请求体多带 listen 字段被忽略 → 200，响应里没有 listen',
    !r.reset && r.status === 200 && r.text.includes('"enabled":false') && !r.text.includes('"listen"'),
    `${r.status} ${r.text.slice(0, 100)}`
  )
  r = await json('GET', '/api/system/remote')
  check(
    '校验失败后设置没变（仍全关、仍无密码）',
    r.text.includes('"enabled":false') && r.text.includes('"password_set":false'),
    r.text.slice(0, 80)
  )

  console.log('—— 开启：域名 + 网段 + 密码（钩子强制实例仍只绑回环）——')
  r = await json('POST', '/api/system/remote', {
    enabled: true,
    allowed_ips: ['203.0.113.0/24', '2001:db8::/32'],
    allowed_hosts: ['Cirrus.Example.com'],
    password: PASSWORD,
  })
  check('PUT 开启 → 200', !r.reset && r.status === 200, String(r.status))
  r = await json('GET', '/api/system/remote')
  check(
    '回读：域名转小写、网段原样、password_set 为真、没有 listen',
    r.text.includes(`"${HOST}"`) &&
      r.text.includes('203.0.113.0/24') &&
      r.text.includes('"password_set":true') &&
      !r.text.includes('"listen"'),
    r.text.slice(0, 140)
  )
  // 开启 = 主服务本该换绑 0.0.0.0；CIRRUS_NO_PUBLIC_LISTEN 钩子让它留在回环。
  if (process.platform === 'win32') {
    const addrs = listeningAddrs(PORT)
    check(
      '开启远程访问后实例仍只监听 127.0.0.1（CIRRUS_NO_PUBLIC_LISTEN）',
      addrs.includes(`127.0.0.1:${PORT}`) && !addrs.some((a) => a.startsWith('0.0.0.0:')),
      addrs.join(' ') || '（netstat 里没有这个端口的监听）'
    )
  } else {
    skip('开启远程访问后实例仍只监听 127.0.0.1', '非 Windows，netstat -ano 不可用')
  }

  console.log('—— 开启后：本机不受影响，远程要密码 ——')
  r = await raw('GET', '/api/system/info')
  check('本机直连仍不要密码 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: withHost })
  check(
    '白名单域名、无凭据 → 401 + WWW-Authenticate: Basic',
    !r.reset && r.status === 401 && /basic/i.test(r.headers['www-authenticate'] ?? ''),
    `${r.status} ${r.headers['www-authenticate'] ?? ''}`
  )
  r = await json('GET', '/api/system/info', undefined, { ...withHost, ...asBasic(PASSWORD, 'admin') })
  check('admin + 正确密码 → 200', !r.reset && r.status === 200, String(r.status))
  r = await json('GET', '/api/system/info', undefined, { ...withHost, ...asBasic(PASSWORD, '路人甲') })
  check('非 admin 用户名（UTF-8）+ 正确密码 → 401', !r.reset && r.status === 401, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic(PASSWORD, 'ADMIN') } })
  check('大小写不同（ADMIN）+ 正确密码 → 401', !r.reset && r.status === 401, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic(PASSWORD, '') } })
  check('空用户名 + 正确密码 → 401', !r.reset && r.status === 401, String(r.status))
  r = await raw('GET', '/', { headers: { ...withHost, ...asBasic(PASSWORD, 'admin') } })
  check('白名单域名 + 密码，打开首页 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic('wrong-once', 'admin') } })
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
      headers: { ...withHost, ...asBasic(PASSWORD, 'admin'), 'content-type': 'application/json' },
      body,
    })
    check(
      `远程 POST ${name} → 403 local_only`,
      !r.reset && r.status === 403 && r.text.includes('local_only'),
      `${r.status} ${r.text.slice(0, 50)}`
    )
  }
  r = await raw('GET', '/api/system/info', { headers: { host: 'other.example', ...asBasic(PASSWORD, 'admin') } })
  check('域名不在白名单（即使带正确密码）→ 连接重置', r.reset, r.reset ? '' : `状态 ${r.status}`)
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, 'x-forwarded-for': '203.0.113.9' } })
  check('转发头 + 白名单域名、无凭据 → 401（转发头不算本机）', !r.reset && r.status === 401, String(r.status))
  r = await raw('GET', '/api/system/info', {
    headers: { ...withHost, 'x-forwarded-for': '203.0.113.9', ...asBasic(PASSWORD, 'admin') },
  })
  check('转发头 + 白名单域名、带凭据 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: { 'x-real-ip': '198.51.100.4' } })
  check('转发头 + 本机 Host、127.0.0.1 不在域名白名单 → 连接重置', r.reset, r.reset ? '' : `状态 ${r.status}`)
  r = await raw10('/api/system/info')
  check('HTTP/1.0 + 本机 Host（开启后也不算本机）→ 连接重置', r.reset, r.reset ? '' : `拿到 ${r.got}`)
  r = await json(
    'POST',
    '/api/system/remote',
    { enabled: false },
    { ...withHost, ...asBasic(PASSWORD, 'admin'), origin: 'https://evil.example' }
  )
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
      err ? String(err).slice(0, 80) : '页面竟然打开了'
    )
    await page.close()
  }
  {
    const page = await observedPage(browser)
    page.authenticate({ username: 'admin', password: 'wrong-password' })
    const resp = await page
      .goto(`http://127.0.0.1:${TUNNEL_PORT}/`, { waitUntil: 'domcontentloaded', timeout: 20000 })
      .catch((e) => ({ status: () => String(e).slice(0, 60) }))
    check('经穿透、错密码 → 401', resp?.status() === 401, String(resp?.status()))
    await page.close()
  }
  {
    const page = await observedPage(browser)
    page.authenticate({ username: 'admin', password: PASSWORD })
    const resp = await page.goto(`http://127.0.0.1:${TUNNEL_PORT}/`, { waitUntil: 'networkidle2', timeout: 45000 })
    check('经穿透、正确密码打开首页 → 200', resp?.status() === 200, String(resp?.status()))
    const shell = await page
      .waitForFunction(() => !!document.querySelector('aside'), { timeout: 15000 })
      .then(
        () => true,
        () => false
      )
    check('应用外壳已渲染', shell)
    await sleep(1500)
    const { seen, errors } = page.state
    const sse = seen.filter((s) => s.url.includes('/api/events'))
    check(
      'SSE /api/events 连上（200）',
      sse.length > 0 && sse.every((s) => s.status === 200),
      JSON.stringify(sse.map((s) => s.status).slice(0, 2))
    )
    const challenged = seen.filter((s) => s.challenge)
    check(
      '页面加载过程中没有「远程密码的 401」（凭据跟着每个请求走）',
      challenged.length === 0,
      JSON.stringify(challenged.slice(0, 3))
    )
    const manifest = seen.find((s) => s.url.endsWith('/manifest.webmanifest'))
    check('PWA 清单 → 200', manifest?.status === 200, String(manifest?.status))
    check('控制台没有「清单抓取失败」', !errors.some((e) => /Manifest/i.test(e)))
    const extra = errors.filter((e) => !localErrors.includes(e))
    check('控制台报错不多于本机会话', extra.length === 0, extra.slice(0, 2).join(' | ').slice(0, 160))
    if (takeShots) await page.screenshot({ path: join(SHOTS, 'remote-session.png') })
    const result = await page.evaluate(async () => {
      const post = (u) => fetch(u, { method: 'POST', headers: { 'content-type': 'application/json' }, body: '{}' })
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
      String(result.open[0])
    )
    check(
      '图标免密码（200）、Service Worker 脚本仍要密码（401）',
      result.noCreds['/pwa-192x192.png'] === 200 && result.noCreds['/sw.js'] === 401,
      JSON.stringify(result.noCreds)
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
      err ? String(err).slice(0, 80) : '页面竟然打开了'
    )
    await page.close()
  }
}

async function davChecks() {
  console.log('—— /dav：WebDAV 并入主服务（实例没有 139 凭据，只测到认证层）——')
  // 判断「是否穿过认证」只看响应有没有 WWW-Authenticate：账号密码正确时请求
  // 会穿过 WebDAV 认证、到文件系统层才因为未登录 139 而失败，状态码与认证无关。
  let r = await json('POST', '/api/system/accounts', {
    name: DAV_USER,
    password: DAV_PASS,
    root: '/',
    permissions: ['read', 'write', 'overwrite', 'delete'],
  })
  let davUserId = null
  try {
    davUserId = JSON.parse(r.text).id ?? null
  } catch {
    /* 形态问题由下一行断言报告 */
  }
  check('/dav：临时账号创建成功', !r.reset && r.status === 200 && !!davUserId, `${r.status} ${r.text.slice(0, 80)}`)
  r = await json('POST', '/api/system/webdav', { enabled: true })
  check(
    '/dav：服务开启，响应只有 enabled',
    !r.reset &&
      r.status === 200 &&
      (() => {
        try {
          const body = JSON.parse(r.text)
          return body.enabled === true && Object.keys(body).sort().join() === 'enabled'
        } catch {
          return false
        }
      })(),
    `${r.status} ${r.text.slice(0, 80)}`
  )

  console.log('—— /dav：远程访问未开启时，到不了 /dav ——')
  r = await json('POST', '/api/system/remote', { enabled: false, allowed_ips: [], allowed_hosts: [] })
  check('/dav 前置：关闭远程访问 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/dav/', { headers: { host: 'evil.example' } })
  check(
    '未开启 + 非白名单 Host 打 /dav/ → 连接重置（一个 HTTP 字节都没有）',
    r.reset,
    r.reset ? '' : `状态 ${r.status}`
  )

  console.log('—— /dav：开启后经穿透代理（Host 原样透传）——')
  r = await json('POST', '/api/system/remote', {
    enabled: true,
    allowed_ips: ['203.0.113.0/24', '2001:db8::/32'],
    allowed_hosts: ['Cirrus.Example.com'],
  })
  check('/dav 前置：重新开启远程访问（密码已在，不重复提供）→ 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('OPTIONS', '/dav/', { port: TUNNEL_PORT })
  check(
    '经穿透、OPTIONS /dav/ 免凭据 → 200 + DAV 头',
    !r.reset && r.status === 200 && !!r.headers.dav,
    `${r.status} dav=${r.headers.dav ?? ''}`
  )
  r = await raw('PROPFIND', '/dav/', { port: TUNNEL_PORT, headers: { depth: '0', 'content-length': '0' } })
  check(
    '经穿透、无凭据 PROPFIND /dav/ → 401，挑战头是 WebDAV 的 realm',
    !r.reset && r.status === 401 && /basic realm="Cirrus WebDAV"/i.test(r.headers['www-authenticate'] ?? ''),
    `${r.status} ${r.headers['www-authenticate'] ?? ''}`
  )
  r = await raw('PROPFIND', '/dav/', {
    port: TUNNEL_PORT,
    headers: { depth: '0', 'content-length': '0', ...asBasic(PASSWORD, 'admin') },
  })
  check(
    '经穿透、只带主服务访问密码 → 仍是 WebDAV 的 401（访问密码对 /dav 无效）',
    !r.reset && r.status === 401 && /basic realm="Cirrus WebDAV"/i.test(r.headers['www-authenticate'] ?? ''),
    `${r.status} ${r.headers['www-authenticate'] ?? ''}`
  )
  r = await raw('PROPFIND', '/dav/', {
    port: TUNNEL_PORT,
    headers: { depth: '0', 'content-length': '0', ...asBasic(DAV_PASS, DAV_USER) },
  })
  check(
    '经穿透、WebDAV 账号密码 → 穿过认证（无 WWW-Authenticate，状态不是 401/429）',
    !r.reset && !r.headers['www-authenticate'] && r.status !== 401 && r.status !== 429,
    `${r.status} ${r.text.slice(0, 60)}`
  )
  r = await raw('GET', '/api/system/info', { port: TUNNEL_PORT, headers: asBasic(PASSWORD, 'admin') })
  check('对照：同一来源、访问密码打普通接口 → 200', !r.reset && r.status === 200, String(r.status))

  console.log('—— /dav：经 nginx 默认代理（Host 被改写 + 转发头）——')
  r = await raw('PROPFIND', '/dav/', {
    port: NGINX_DEFAULT_PORT,
    headers: { depth: '0', 'content-length': '0', ...asBasic(DAV_PASS, DAV_USER) },
  })
  check('经 nginx 默认形态打 /dav/ → 拿不到任何内容（连接被重置）', r.reset, r.reset ? 'RST' : `状态 ${r.status}`)

  console.log('—— /dav：本机直连时浏览器规则让路 ——')
  r = await raw('PROPFIND', '/dav/', {
    headers: { depth: '0', 'content-length': '0', origin: 'http://evil.example' },
  })
  check(
    '本机直连、跨站 Origin 打 /dav/ → 不被浏览器规则 403，到达 WebDAV 认证',
    !r.reset && r.status === 401 && /basic realm="Cirrus WebDAV"/i.test(r.headers['www-authenticate'] ?? ''),
    `${r.status} ${r.headers['www-authenticate'] ?? ''}`
  )
  r = await raw('POST', '/api/files/mkdir', {
    headers: { origin: 'http://evil.example', 'content-type': 'application/json' },
    body: '{}',
  })
  check('对照：同样的 Origin POST /api/files/mkdir → 403', !r.reset && r.status === 403, String(r.status))

  console.log('—— /dav：爬出前缀的路径（裸 socket 原样发出）——')
  for (const target of ['/dav/..', '/dav/../x', '/dav/%2e%2e']) {
    const res = await rawText(
      `PROPFIND ${target} HTTP/1.1\r\nHost: 127.0.0.1:${PORT}\r\nDepth: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n`
    )
    const status = statusOfBytes(res.got)
    check(
      `爬出前缀的路径 ${target} → 4xx 且不是 HTML`,
      status >= 400 && status < 500 && !/<html/i.test(res.got),
      `状态 ${status}`
    )
  }

  console.log('—— /dav：服务关闭 ——')
  r = await json('POST', '/api/system/webdav', { enabled: false })
  let offEnabled = null
  try {
    offEnabled = JSON.parse(r.text)?.enabled
  } catch {
    /* 形态问题由下一行断言报告 */
  }
  check(
    '/dav：关闭服务 → 200 且 enabled=false',
    !r.reset && r.status === 200 && offEnabled === false,
    `${r.status} ${r.text.slice(0, 60)}`
  )
  r = await raw('OPTIONS', '/dav/')
  check(
    '关闭后 OPTIONS /dav/ → 404 空体、不是 HTML',
    !r.reset && r.status === 404 && r.text === '',
    `${r.status} ${JSON.stringify(r.text.slice(0, 40))}`
  )
  r = await raw('GET', '/dav/')
  check(
    '关闭后 GET /dav/ → 404 空体、不是 HTML',
    !r.reset && r.status === 404 && r.text === '',
    `${r.status} ${JSON.stringify(r.text.slice(0, 40))}`
  )
  r = await json('POST', '/api/system/accounts/delete', { id: davUserId })
  check(
    '/dav：临时账号已删除（服务关闭时允许删到 0 个）',
    !r.reset && r.status === 200,
    `${r.status} ${r.text.slice(0, 60)}`
  )
  // 远程访问保持开启：下一段（错密码限速）要在开启状态下跑，由它的收尾关闭
}

/**
 * 账号会话：登录与限定。账号经「本机直连 = 主人身份」的管理接口建出来（临时配置的脱网实例，
 * 不会碰任何真实账号），账号侧的请求经穿透代理（Host 原样透传）+ Basic 账号凭据发出。
 * 离线实例没有 139 凭据：过权限 / 根检查的请求会打到业务层才失败（401），这类用例断言
 * 「没有被 403 forbidden / out_of_scope 拒掉」，真正「200 + 数据」的验证在冒烟的账号会话节
 * 与 diag-delete-perm.mjs（真实账号）。
 */
async function accountChecks() {
  console.log('—— 账号会话：登录与限定 ——')
  const ACC_ROOT = `/cirrus-test/diag-acc-${Date.now().toString(36)}`
  const accUsers = [
    { name: 'diag-acc-web', password: 'diag-acc-web-pass', root: ACC_ROOT, permissions: ['web'] },
    { name: 'diag-acc-davonly', password: 'diag-acc-dav-pass', root: ACC_ROOT, permissions: ['read'] },
    { name: 'diag-acc-upload', password: 'diag-acc-up-pass', root: ACC_ROOT, permissions: ['read', 'write'] },
    {
      name: 'diag-acc-delete',
      password: 'diag-acc-del-pass',
      root: ACC_ROOT,
      permissions: ['read', 'write', 'overwrite', 'delete'],
    },
  ]
  const created = []
  for (const u of accUsers) {
    const r = await json('POST', '/api/system/accounts', u)
    let id = null
    try {
      id = JSON.parse(r.text).id ?? null
    } catch {
      /* 形态问题由断言报告 */
    }
    check(`临时账号 ${u.name} 创建成功`, !r.reset && r.status === 200 && !!id, `${r.status} ${r.text.slice(0, 80)}`)
    if (id) created.push({ ...u, id })
  }
  // 账号名 admin 保留给远程主人：新建 / 改名都 400（大小写不敏感）
  for (const name of ['admin', 'ADMIN']) {
    const reserved = await json('POST', '/api/system/accounts', {
      name,
      password: 'whatever-pass',
      root: ACC_ROOT,
      permissions: ['web'],
    })
    check(
      `账号名 ${name} 是保留名：新建 → 400`,
      !reserved.reset && reserved.status === 400 && reserved.text.includes('保留'),
      `${reserved.status} ${reserved.text.slice(0, 60)}`
    )
  }
  const webAcc = created.find((a) => a.name === 'diag-acc-web')
  const uploadAcc = created.find((a) => a.name === 'diag-acc-upload')
  const davOnlyAcc = created.find((a) => a.name === 'diag-acc-davonly')
  const deleteAcc = created.find((a) => a.name === 'diag-acc-delete')
  if (!webAcc || !davOnlyAcc || !uploadAcc || !deleteAcc) {
    check('账号会话前提（临时账号建齐）', false, '缺账号，本段其余用例跳过')
    return
  }
  {
    const renamed = await json('POST', '/api/system/accounts/update', {
      id: webAcc.id,
      name: 'Admin',
      permissions: ['web'],
    })
    check(
      '已有账号改名成 Admin → 400（保留名）',
      !renamed.reset && renamed.status === 400 && renamed.text.includes('保留'),
      `${renamed.status} ${renamed.text.slice(0, 60)}`
    )
    const after = await json('GET', '/api/system/accounts')
    check(
      '被拒的改名没有落盘（账号名未变）',
      after.text.includes('"diag-acc-web"') && !after.text.includes('"Admin"'),
      after.status
    )
  }

  /** 经穿透代理的账号请求头 */
  const asAccount = (a, password = a.password) => ({
    port: TUNNEL_PORT,
    headers: { ...withHost, ...asBasic(password, a.name) },
  })
  /** 取会话里的权限表（取不到给 null，由断言报告） */
  const sessionOf = async (a) => {
    const res = await raw('GET', '/api/auth/status', asAccount(a))
    try {
      return { res, session: JSON.parse(res.text)?.session ?? null }
    } catch {
      return { res, session: null }
    }
  }
  /** 这条请求有没有被权限闸以 403 forbidden 拒掉 */
  const denied = (res) => !res.reset && res.status === 403 && res.text.includes('forbidden')

  // ① 有 web 的账号过认证，session 形态正确
  let r = await raw('GET', '/api/auth/status', asAccount(webAcc))
  let accStatus = null
  try {
    accStatus = JSON.parse(r.text)
  } catch {
    /* 形态问题由断言报告 */
  }
  check(
    '账号（有 web）用户名 + 密码过认证：session.kind=account、root 与 permissions 正确',
    !r.reset &&
      r.status === 200 &&
      accStatus?.session?.kind === 'account' &&
      accStatus.session.root === ACC_ROOT &&
      JSON.stringify(accStatus.session.permissions) === JSON.stringify(['web']),
    `${r.status} ${r.text.slice(0, 120)}`
  )
  check(
    '账号会话的 account 与 token_expire_time 为 null',
    accStatus?.account === null && accStatus?.token_expire_time === null,
    r.text.slice(0, 120)
  )

  // ② 密码错 → 401
  r = await raw('GET', '/api/auth/status', asAccount(webAcc, 'totally-wrong'))
  check('账号密码错 → 401', !r.reset && r.status === 401, String(r.status))

  // ③ 没有 web 权限的账号 → 401
  r = await raw('GET', '/api/auth/status', asAccount(davOnlyAcc))
  check('没有 web 权限的账号 → 401', !r.reset && r.status === 401, `${r.status} ${r.text.slice(0, 60)}`)

  // ④ 主人凭据 = 固定用户名 admin + 访问密码
  r = await raw('GET', '/api/auth/status', {
    port: TUNNEL_PORT,
    headers: { ...withHost, ...asBasic(PASSWORD, 'admin') },
  })
  let ownerSession = null
  try {
    ownerSession = JSON.parse(r.text)?.session ?? null
  } catch {
    /* 形态问题由断言报告 */
  }
  check(
    '主人凭据（admin + 访问密码）过认证：session.kind=owner、root=/、权限全有',
    !r.reset &&
      r.status === 200 &&
      ownerSession?.kind === 'owner' &&
      ownerSession?.root === '/' &&
      JSON.stringify(ownerSession?.permissions) === JSON.stringify(['read', 'write', 'overwrite', 'delete']),
    `${r.status} ${r.text.slice(0, 120)}`
  )
  // 主人只认固定用户名 admin：拿账号的用户名 + 访问密码 → 401（先账号后主人，
  // 账号密码对不上、主人又只认 admin，两头落空）。
  r = await raw('GET', '/api/auth/status', {
    port: TUNNEL_PORT,
    headers: { ...withHost, ...asBasic(PASSWORD, webAcc.name) },
  })
  check('账号用户名 + 主人访问密码 → 401', !r.reset && r.status === 401, String(r.status))

  // ⑤ 根文件夹限定
  r = await raw('GET', `/api/files/list?path=${encodeURIComponent(ACC_ROOT)}`, asAccount(webAcc))
  check(
    '根内路径不被根检查拒绝（离线实例过根检查、到业务层失败）',
    !r.reset && !(r.status === 403 && r.text.includes('out_of_scope')),
    `${r.status} ${r.text.slice(0, 60)}`
  )
  r = await raw('GET', `/api/files/list?path=${encodeURIComponent('/手机图片')}`, asAccount(webAcc))
  check(
    '根外路径 → 403 out_of_scope',
    !r.reset && r.status === 403 && r.text.includes('out_of_scope'),
    `${r.status} ${r.text.slice(0, 60)}`
  )
  r = await raw('GET', `/api/files/list?path=${encodeURIComponent(`${ACC_ROOT}/../手机图片`)}`, asAccount(webAcc))
  check(
    '根内带 .. 爬出根 → 403 out_of_scope',
    !r.reset && r.status === 403 && r.text.includes('out_of_scope'),
    `${r.status} ${r.text.slice(0, 60)}`
  )
  r = await raw('GET', '/api/gallery', asAccount(webAcc))
  if (!r.reset && r.status === 200) {
    let items = []
    try {
      items = JSON.parse(r.text)?.items ?? []
    } catch {
      /* 形态问题由断言报告 */
    }
    check(
      'gallery 条目全部落在根文件夹内',
      items.every((i) => typeof i.path === 'string' && (i.path === ACC_ROOT || i.path.startsWith(`${ACC_ROOT}/`))),
      `共 ${items.length} 条 ${items
        .slice(0, 2)
        .map((i) => i.path)
        .join(' ')}`
    )
  } else {
    skip('gallery 条目全部落在根文件夹内', `实例未登录 139，/api/gallery → ${r.reset ? '连接重置' : r.status}`)
  }

  // ⑥ 权限限定（webAcc 只有 web）：上传 / 新建 / 删除类 / 回收站全部 403 forbidden
  r = await json(
    'POST',
    '/api/files/mkdir',
    { path: `${ACC_ROOT}/no-permission` },
    { ...withHost, ...asBasic(webAcc.password, webAcc.name) },
    TUNNEL_PORT
  )
  check('没有 web-upload：POST /api/files/mkdir → 403 forbidden', denied(r), `${r.status} ${r.text.slice(0, 60)}`)
  r = await raw('GET', '/api/recycle', asAccount(webAcc))
  check('没有 web-delete：GET /api/recycle → 403 forbidden', denied(r), `${r.status} ${r.text.slice(0, 60)}`)

  /** 以账号身份经穿透代理发一个 JSON 请求 */
  const accJson = (a, method, path, value) =>
    json(method, path, value, { ...withHost, ...asBasic(a.password, a.name) }, TUNNEL_PORT)
  r = await accJson(webAcc, 'POST', '/api/upload/begin', {
    path: `${ACC_ROOT}/`,
    files: [{ name: 'no-permission.txt', size: 3 }],
  })
  check('没有 web-upload：POST /api/upload/begin → 403 forbidden', denied(r), `${r.status} ${r.text.slice(0, 60)}`)
  /** 删除类的四条写路由，请求体都指向根内的样本路径 */
  const deleteRoutes = [
    ['rename', '/api/files/rename', { source: `${ACC_ROOT}/a.txt`, target_name: 'b.txt' }],
    ['move', '/api/files/move', { sources: [`${ACC_ROOT}/a.txt`], target_dir: `${ACC_ROOT}/sub` }],
    [
      'copy',
      '/api/files/copy',
      { sources: [`${ACC_ROOT}/a.txt`], target_dir: `${ACC_ROOT}/sub`, allow_file_conflict: true },
    ],
    ['delete', '/api/files/delete', { path: `${ACC_ROOT}/a.txt`, recursive: false }],
  ]

  // ⑥b 只上传账号（web + web-upload）：新建放行；删除类与回收站 403 forbidden
  {
    const { res, session } = await sessionOf(uploadAcc)
    check(
      '只上传账号的会话权限 = web, web-upload',
      res.status === 200 && JSON.stringify(session?.permissions) === JSON.stringify(['read', 'write']),
      `${res.status} ${res.text.slice(0, 100)}`
    )
    const mk = await accJson(uploadAcc, 'POST', '/api/files/mkdir', { path: `${ACC_ROOT}/u-dir` })
    check(
      '只上传账号：POST /api/files/mkdir 不被权限闸拒（离线实例停在业务层）',
      !mk.reset && !denied(mk),
      `${mk.status} ${mk.text.slice(0, 60)}`
    )
    for (const [label, path, value] of deleteRoutes) {
      const res = await accJson(uploadAcc, 'POST', path, value)
      check(`只上传账号：${label} → 403 forbidden`, denied(res), `${res.status} ${res.text.slice(0, 60)}`)
    }
    const rc = await raw('GET', '/api/recycle', asAccount(uploadAcc))
    check('只上传账号：GET /api/recycle → 403 forbidden', denied(rc), `${rc.status} ${rc.text.slice(0, 60)}`)
    // 覆盖闸要先实时拉云端列表；离线实例拉不到 → 判不了就不传（不是 403 forbidden，也不建任务）。
    // 「同名 → 403、不同名 → 放行」要真实账号，见 diag-delete-perm.mjs。
    const up = await uploadRaw(`${ACC_ROOT}/`, asAccount(uploadAcc).headers, 'acc-task.txt')
    const list = await raw('GET', '/api/transfers', asAccount(uploadAcc))
    let own = []
    try {
      own = JSON.parse(list.text) ?? []
    } catch {
      /* 形态问题由断言报告 */
    }
    check(
      '只上传账号上传：离线实例判不了同名 → 不放行、不建任务',
      !up.reset && !denied(up) && up.status !== 200 && own.length === 0,
      `${up.status} ${up.text.slice(0, 60)}；任务 ${own.length} 个`
    )
    // 登记接口（新前端的第一步）同样先预检：离线实例列不了云端 → 判不了就不登记、不建任务。
    const beg = await accJson(uploadAcc, 'POST', '/api/upload/begin', {
      path: `${ACC_ROOT}/`,
      files: [{ name: 'acc-task.txt', size: 3 }],
    })
    const list2 = await raw('GET', '/api/transfers', asAccount(uploadAcc))
    let own2 = []
    try {
      own2 = JSON.parse(list2.text) ?? []
    } catch {
      /* 形态问题由断言报告 */
    }
    check(
      '只上传账号登记上传：离线实例判不了同名 → 不登记、不建任务',
      !beg.reset && beg.status !== 200 && own2.length === 0,
      `${beg.status} ${beg.text.slice(0, 60)}；任务 ${own2.length} 个`
    )
  }

  // ⑥c 删除账号（web + web-delete，根不是 /）：新建与删除类放行；回收站因根限定 403
  {
    const { res, session } = await sessionOf(deleteAcc)
    check(
      '删除账号的会话权限补齐为 web, web-upload, web-delete',
      res.status === 200 &&
        JSON.stringify(session?.permissions) === JSON.stringify(['read', 'write', 'overwrite', 'delete']),
      `${res.status} ${res.text.slice(0, 100)}`
    )
    const mk = await accJson(deleteAcc, 'POST', '/api/files/mkdir', { path: `${ACC_ROOT}/d-dir` })
    check(
      '删除账号：POST /api/files/mkdir 不被权限闸拒（离线实例停在业务层）',
      !mk.reset && !denied(mk),
      `${mk.status} ${mk.text.slice(0, 60)}`
    )
    for (const [label, path, value] of deleteRoutes) {
      const res = await accJson(deleteAcc, 'POST', path, value)
      check(
        `删除账号：${label} 不被权限闸拒（离线实例停在业务层）`,
        !res.reset && !denied(res),
        `${res.status} ${res.text.slice(0, 60)}`
      )
    }
    const rc = await raw('GET', '/api/recycle', asAccount(deleteAcc))
    check('删除账号但根不是 /：GET /api/recycle → 403 forbidden', denied(rc), `${rc.status} ${rc.text.slice(0, 60)}`)
  }

  // ⑦ 账号会话访问管理 / 同步 / 登出接口一律 403 forbidden
  for (const [label, method, path, body] of [
    ['GET /api/system/remote', 'GET', '/api/system/remote', undefined],
    ['PUT /api/system/webdav', 'POST', '/api/system/webdav', { enabled: false }],
    ['GET /api/system/accounts', 'GET', '/api/system/accounts', undefined],
    ['GET /api/sync-tasks', 'GET', '/api/sync-tasks', undefined],
    ['POST /api/auth/logout', 'POST', '/api/auth/logout', '{}'],
  ]) {
    r = await json(method, path, body, { ...withHost, ...asBasic(webAcc.password, webAcc.name) }, TUNNEL_PORT)
    check(
      `账号会话 ${label} → 403 forbidden`,
      !r.reset && r.status === 403 && r.text.includes('forbidden'),
      `${r.status} ${r.text.slice(0, 50)}`
    )
  }

  // ⑧ 账号会话的传输列表只含它自己发起的任务：主人（本机直连）先登记一个下载任务
  //    （POST /api/downloads 只登记 pending，不碰云端，离线实例也能建出任务）
  r = await json('POST', '/api/downloads', { remote_path: '/owner-task.txt' })
  let ownerTaskId = null
  try {
    ownerTaskId = JSON.parse(r.text)?.task_id ?? null
  } catch {
    /* 形态问题由断言报告 */
  }
  check(
    '主人（本机直连）下载任务创建成功',
    !r.reset && r.status === 200 && !!ownerTaskId,
    `${r.status} ${r.text.slice(0, 60)}`
  )
  const ownerList = await raw('GET', '/api/transfers')
  let ownerIds = []
  try {
    ownerIds = (JSON.parse(ownerList.text) ?? []).map((t) => t.id)
  } catch {
    /* 形态问题由断言报告 */
  }
  check('主人自己的传输列表含该任务', ownerTaskId !== null && ownerIds.includes(ownerTaskId), ownerIds.join(','))
  r = await raw('GET', '/api/transfers', asAccount(webAcc))
  let accIds = []
  try {
    accIds = (JSON.parse(r.text) ?? []).map((t) => t.id)
  } catch {
    /* 形态问题由断言报告 */
  }
  check(
    '账号会话的传输列表不含主人的任务',
    !r.reset && r.status === 200 && !accIds.includes(ownerTaskId),
    `账号可见 ${accIds.length} 个`
  )
  // 账号自己发起的任务在列表里、主人的仍不在（下载登记同样按发起账号隔离）。
  {
    r = await accJson(deleteAcc, 'POST', '/api/downloads', { remote_path: `${ACC_ROOT}/acc-task.txt` })
    let accTaskId = null
    try {
      accTaskId = JSON.parse(r.text)?.task_id ?? null
    } catch {
      /* 形态问题由断言报告 */
    }
    if (accTaskId) {
      r = await raw('GET', '/api/transfers', asAccount(deleteAcc))
      let accOwn = []
      try {
        accOwn = (JSON.parse(r.text) ?? []).map((t) => t.id)
      } catch {
        /* 形态问题由断言报告 */
      }
      check(
        '账号自己的任务在列表里、主人的不在',
        accOwn.includes(accTaskId) && !accOwn.includes(ownerTaskId),
        `ids=${accOwn.join(',')}`
      )
      r = await raw('GET', '/api/transfers', asAccount(uploadAcc))
      let upOwn = []
      try {
        upOwn = (JSON.parse(r.text) ?? []).map((t) => t.id)
      } catch {
        /* 形态问题由断言报告 */
      }
      check(
        '另一个账号的任务也不可见',
        !r.reset && r.status === 200 && !upOwn.includes(accTaskId) && !upOwn.includes(ownerTaskId),
        `账号可见 ${upOwn.length} 个`
      )
    } else {
      skip('账号自己的任务在列表里、主人的不在', `账号登记下载被拒（${r.status}），无法构造`)
    }
  }

  // 收尾：删临时账号（账号不占云端空间，直接删即可）
  for (const a of created) {
    const d = await json('POST', '/api/system/accounts/delete', { id: a.id })
    check(`临时账号 ${a.name} 已删除`, !d.reset && d.status === 200, String(d.status))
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
    statuses.join(' ')
  )
  let r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic(PASSWORD, 'admin') } })
  check('封禁期间正确密码也 → 429', !r.reset && r.status === 429, String(r.status))
  r = await raw('GET', '/api/system/info')
  check('封禁不影响本机直连 → 200', !r.reset && r.status === 200, String(r.status))
  r = await json('POST', '/api/system/remote', { enabled: false, allowed_ips: [], allowed_hosts: [] })
  check('本机关闭远程访问 → 200', !r.reset && r.status === 200, String(r.status))
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic(PASSWORD, 'admin') } })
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
await writeFile(join(configDir, 'config.toml'), `port = ${PORT}\nauto_open = false\nautostart = false\n`)

/** 起实例；返回 { child, pid }。stdout / stderr 全丢：顺带验证控制台管道断开不会拖垮请求。 */
function startInstance() {
  const child = spawn(EXE, ['--hidden'], {
    env: {
      ...process.env,
      CIRRUS_CONFIG_DIR: configDir,
      CIRRUS_CACHE_DIR: cacheDir,
      CIRRUS_NO_TRAY: '1',
      // 远程访问开着时主服务本会绑 0.0.0.0，开发机上首次监听非回环地址会弹
      // Windows 防火墙提示——钩子强制它始终只绑回环（见文件头注释）。
      CIRRUS_NO_PUBLIC_LISTEN: '1',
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
  await davChecks()
  await accountChecks()
  await lockoutAndDisable()
  // 重启后设置仍在：开启（已有密码）→ 重启 → 回读一致
  let r = await json('POST', '/api/system/remote', { enabled: true, allowed_ips: [], allowed_hosts: [HOST] })
  check('再次开启（已有密码，不再提供）→ 200', !r.reset && r.status === 200, String(r.status))
  stopInstance(instance)
  await sleep(800)
  instance = startInstance()
  check('实例重启后应答', await waitInstance())
  r = await json('GET', '/api/system/remote')
  check(
    '重启后设置仍在：开启、域名在白名单、密码已设置',
    r.text.includes('"enabled":true') && r.text.includes(`"${HOST}"`) && r.text.includes('"password_set":true'),
    r.text.slice(0, 120)
  )
  // 落盘的 [remote] 段只有 enabled / allowed_ips / allowed_hosts / password_hash：
  // 没有 listen 这个键（两道开关合成一道后已取消）
  const configText = readFileSync(join(configDir, 'config.toml'), 'utf8')
  check(
    '落盘的 config.toml 有 enabled 且没有 listen 键',
    configText.includes('enabled') && !/^\s*listen\s*=/m.test(configText),
    configText
      .split('\n')
      .filter((l) => /listen|enabled/.test(l))
      .join(' ')
      .slice(0, 120)
  )
  r = await raw('GET', '/api/system/info', { headers: { ...withHost, ...asBasic(PASSWORD, 'admin') } })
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
console.log(
  `\n合计 ${total} 项，失败 ${failed} 项${skipped.length ? `，跳过 ${skipped.length} 项（${skipped.join('、')}）` : ''}`
)
process.exit(failed > 0 || total === 0 ? 1 : 0)
