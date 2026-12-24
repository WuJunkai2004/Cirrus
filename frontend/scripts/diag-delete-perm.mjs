// 一次性诊断：网页侧「删除」权限（web-delete）在**真实 139 账号**上的行为——只上传账号上传时的
// 覆盖闸（目标位置已有同名条目 → 整个请求 403、一个都不传；两步上传的登记接口同此，且同名同大小
// 的算上次传上去的、跳过不算撞）、目录上传的落点、删除类路由的权限归类、回收站的根限定、老账号
// （只有 web-manage）的兼容。脱网单测与 diag-remote.mjs 只能测到判定逻辑，闸门要靠云端列表判
// 「存在与否」，所以必须在真账号上跑。改 api/upload.rs 的覆盖闸 / begin、state.rs 的
// fresh_dir_names / fresh_dir_items、guard.rs 的归类、config.rs 的隐含链后跑一遍：
//
//   npm --prefix frontend run build            // 实例要用当前的前端产物（debug 构建运行时读 dist）
//   cargo build -p cirrus                      // 测的是 target/debug/cirrus.exe（与用户的 exe 同一个文件：
//                                              //   先 taskkill //IM cirrus.exe //F 再构建，测完重新启动它）
//   node frontend/scripts/diag-delete-perm.mjs
//
// 做法：临时配置目录里放一份真实凭据的副本（credentials.toml，结束即删、不打印），起一个只绑回环的
// 独立实例（CIRRUS_NO_PUBLIC_LISTEN=1，端口默认 13941，不碰 13900、不碰用户的 config.toml），账号
// 会话经一个改写 Host 的本地代理（默认 13945）发出。临时账号只存在于此实例的临时配置里。
//
// 云端副作用只在专用测试目录里：自建 /cirrus-test/diag-del-<时间戳>/，样本文件都是自己造的，
// 文件名一律带本次运行的前缀 del-<时间戳>-。结束时把自建目录移入回收站，再按「id + 名字前缀」把
// 自己的回收站条目彻底删掉——绝不清空回收站、绝不模糊批删。**会写真实云盘，跑之前先告诉用户。**
import { spawn } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs'
import { writeFile } from 'node:fs/promises'
import http from 'node:http'
import net from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..')
const EXE = join(REPO, 'target', 'debug', process.platform === 'win32' ? 'cirrus.exe' : 'cirrus')
const PORT = Number(process.env.CIRRUS_DIAG_DEL_PORT ?? 13941)
const PROXY_PORT = PORT + 4
const HOST = 'cirrus.example.com'
const PASSWORD = 'diag-secret'
// 真实凭据所在：与后端一致——CIRRUS_CONFIG_DIR，没设则 %APPDATA%\cirrus
const REAL_CREDENTIALS = join(process.env.CIRRUS_CONFIG_DIR ?? join(process.env.APPDATA, 'cirrus'), 'credentials.toml')
const TEST_PARENT = '/cirrus-test'
const TS = Date.now().toString(36)
const TMP_NAME = `diag-del-${TS}`
const TMP = `${TEST_PARENT}/${TMP_NAME}`
// 样本文件名前缀：回收站里靠它认领自己的条目（时间戳保证不会匹配到别的条目）
const P = `del-${TS}-`

let total = 0
let failed = 0
function check(name, ok, detail = '') {
  total++
  if (!ok) failed++
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  — ' + detail : ''}`)
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

function portFree(port) {
  return new Promise((resolveFree) => {
    const probe = net.createServer()
    probe.once('error', () => resolveFree(false))
    probe.listen(port, '127.0.0.1', () => probe.close(() => resolveFree(true)))
  })
}

/** HTTP/1.1 请求；`viaProxy` = 经本地代理（远程会话形态）。连接被重置返回 `{ reset: true }`。 */
function raw(method, path, { headers = {}, body, viaProxy = false } = {}) {
  return new Promise((resolveRaw) => {
    const req = http.request(
      {
        host: '127.0.0.1',
        port: viaProxy ? PROXY_PORT : PORT,
        method,
        path,
        headers: viaProxy ? { host: HOST, ...headers } : headers,
        agent: false,
      },
      (res) => {
        let text = ''
        res.setEncoding('utf8')
        res.on('data', (c) => (text += c))
        res.on('end', () => resolveRaw({ reset: false, status: res.statusCode, headers: res.headers, text }))
      }
    )
    req.setTimeout(120_000, () => req.destroy(new Error('timeout')))
    req.on('error', (e) => resolveRaw({ reset: e.code === 'ECONNRESET', error: e.code ?? String(e) }))
    if (body !== undefined) req.write(body)
    req.end()
  })
}
const json = (method, path, value, viaProxy = false, headers = {}) =>
  raw(method, path, {
    viaProxy,
    headers: { 'content-type': 'application/json', ...headers },
    body: value === undefined ? undefined : JSON.stringify(value),
  })
const asBasic = (username, password) => ({
  authorization: 'Basic ' + Buffer.from(`${username}:${password}`, 'utf8').toString('base64'),
})

/**
 * multipart 上传（与前端 api/uploads.ts 同形态：path / force / files 字段）。
 * `files` 的每一项是 [文件名（可带相对子路径）, 内容]。`task` 给了就是流给登记过的任务（?task=）。
 */
function upload(remoteDir, files, { force = false, account, task } = {}) {
  const boundary = '----cirrusdiagdeleteperm'
  const parts = [
    `--${boundary}\r\nContent-Disposition: form-data; name="path"\r\n\r\n${remoteDir}\r\n`,
    `--${boundary}\r\nContent-Disposition: form-data; name="force"\r\n\r\n${force ? 'true' : 'false'}\r\n`,
  ]
  for (const [filename, content] of files) {
    parts.push(
      `--${boundary}\r\nContent-Disposition: form-data; name="files"; filename="${filename}"\r\n` +
        `Content-Type: text/plain\r\n\r\n${content}\r\n`
    )
  }
  parts.push(`--${boundary}--\r\n`)
  const body = Buffer.from(parts.join(''), 'utf8')
  return raw('POST', task ? `/api/upload?task=${encodeURIComponent(task)}` : '/api/upload', {
    viaProxy: Boolean(account),
    headers: {
      'content-type': `multipart/form-data; boundary=${boundary}`,
      'content-length': String(body.length),
      ...(account ? asBasic(account.name, account.password) : {}),
    },
    body,
  })
}

/** 等一个传输任务到终态；`account` 给了就按它的身份查（任务按发起账号隔离）。 */
async function waitTask(id, account, timeoutMs = 120_000) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    const r = await raw('GET', '/api/transfers', {
      viaProxy: Boolean(account),
      headers: account ? asBasic(account.name, account.password) : {},
    })
    let task = null
    try {
      task = (JSON.parse(r.text) ?? []).find((t) => t.id === id) ?? null
    } catch {
      /* 形态问题由断言报告 */
    }
    if (task && ['finished', 'failed', 'cancelled'].includes(task.status)) return task
    await sleep(500)
  }
  return null
}
const taskIds = async (account) => {
  const r = await raw('GET', '/api/transfers', {
    viaProxy: Boolean(account),
    headers: account ? asBasic(account.name, account.password) : {},
  })
  try {
    return (JSON.parse(r.text) ?? []).map((t) => t.id)
  } catch {
    return null
  }
}
/** 目录里的条目名（`kind` 可选 'file' | 'dir'）；拿不到返回 null。 */
async function names(dirPath, account, kind) {
  const r = await raw('GET', `/api/files/list?path=${encodeURIComponent(dirPath)}`, {
    viaProxy: Boolean(account),
    headers: account ? asBasic(account.name, account.password) : {},
  })
  try {
    const items = JSON.parse(r.text)?.items ?? []
    return items.filter((i) => !kind || i.kind === kind).map((i) => i.name)
  } catch {
    return null
  }
}
const denied = (r) => !r.reset && r.status === 403 && r.text.includes('"forbidden"')
/** 发一个上传并等它结束：返回 { res, task }（任务没建出来或没等到终态时 task 为 null）。 */
async function uploadAndWait(remoteDir, files, opts = {}) {
  const res = await upload(remoteDir, files, opts)
  let id = null
  try {
    id = JSON.parse(res.text)?.task_id ?? null
  } catch {
    /* 形态问题由断言报告 */
  }
  const task = id ? await waitTask(id, opts.account) : null
  return { res, task }
}
/**
 * 新前端的两步上传：先登记（POST /api/upload/begin），建了任务就把没被跳过的文件流给它
 * （POST /api/upload?task=），等任务结束。返回 { res, plan, data, task }。
 */
async function beginStream(remoteDir, files, { force = false, account, feedAs } = {}) {
  const res = await raw('POST', '/api/upload/begin', {
    viaProxy: Boolean(account),
    headers: {
      'content-type': 'application/json',
      ...(account ? asBasic(account.name, account.password) : {}),
    },
    body: JSON.stringify({
      path: remoteDir,
      force,
      files: files.map(([name, content]) => ({ name, size: Buffer.byteLength(content) })),
    }),
  })
  let plan = null
  try {
    plan = JSON.parse(res.text)
  } catch {
    /* 形态问题由断言报告 */
  }
  if (res.reset || res.status !== 200 || !plan?.task_id) return { res, plan, data: null, task: null }
  const rest = files.filter(([name]) => !plan.skip.includes(name))
  // `feedAs`：换一个身份去喂数据（任务只认登记它的会话）
  const data = await upload(remoteDir, rest, { force, account: feedAs ?? account, task: plan.task_id })
  // 数据没被收下（身份不对等）：任务没人喂，到点自己作废，这里不等它
  if (data.reset || data.status !== 200) return { res, plan, data, task: null }
  return { res, plan, data, task: await waitTask(plan.task_id, account) }
}

// ---------- 主流程 ----------

if (!existsSync(EXE)) {
  console.error(`找不到 ${EXE}，先 cargo build -p cirrus`)
  process.exit(2)
}
if (!existsSync(REAL_CREDENTIALS)) {
  console.error(`找不到真实凭据 ${REAL_CREDENTIALS}（本机要先登录 139）；这个脚本必须连真实账号`)
  process.exit(2)
}
for (const port of [PORT, PROXY_PORT]) {
  if (!(await portFree(port))) {
    console.error(`端口 ${port} 被占用，换个端口：CIRRUS_DIAG_DEL_PORT=<空闲端口>`)
    process.exit(2)
  }
}

// 实例的配置（含凭据副本）与缓存都落在系统临时目录下，跑完删除
const tmp = mkdtempSync(join(tmpdir(), 'cirrus-diag-delete-'))
const configDir = join(tmp, 'config')
const cacheDir = join(tmp, 'cache')
mkdirSync(configDir)
mkdirSync(cacheDir)
await writeFile(join(configDir, 'config.toml'), `port = ${PORT}\nauto_open = false\nautostart = false\n`)
copyFileSync(REAL_CREDENTIALS, join(configDir, 'credentials.toml'))

function startInstance() {
  const child = spawn(EXE, ['--hidden'], {
    env: {
      ...process.env,
      CIRRUS_CONFIG_DIR: configDir,
      CIRRUS_CACHE_DIR: cacheDir,
      CIRRUS_NO_TRAY: '1',
      // 远程访问开着时主服务本会绑 0.0.0.0（开发机上会弹防火墙提示）；钩子让它始终只绑回环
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

/** 把请求转给实例、把 Host 改写成白名单域名的本地代理（模拟穿透）。 */
function proxy(port) {
  return new Promise((resolveProxy) => {
    const server = http.createServer((req, res) => {
      const headers = { ...req.headers, host: HOST }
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

const instance = startInstance()
let via = null
let tornDown = false
/** 收尾：关代理、停实例、删临时目录（里面有凭据副本）。幂等，三条退出路径共用。 */
async function teardown() {
  if (tornDown) return
  tornDown = true
  if (via) via.close()
  stopInstance(instance)
  await sleep(1000)
  try {
    rmSync(tmp, { recursive: true, force: true })
  } catch {
    /* Windows 上文件可能还被占着；下面会报告 */
  }
  if (existsSync(join(configDir, 'credentials.toml'))) {
    console.error(`!! 凭据副本没删掉：${join(configDir, 'credentials.toml')}（请手动删除）`)
    failed++
  }
}

try {
  // ---------- 起实例、开远程访问、建临时账号 ----------
  let up = false
  for (const deadline = Date.now() + 30_000; Date.now() < deadline;) {
    const r = await raw('GET', '/api/system/info').catch(() => null)
    if (r && !r.reset && r.status === 200) {
      up = true
      break
    }
    await sleep(300)
  }
  check('临时实例起来并应答本机请求', up)
  if (!up) throw new Error('实例没起来')

  let r = await raw('GET', '/api/auth/status')
  let loggedIn = false
  try {
    loggedIn = JSON.parse(r.text)?.logged_in === true
  } catch {
    /* 形态问题由断言报告 */
  }
  check('实例已登录 139（凭据副本生效）', loggedIn, String(r.status))
  if (!loggedIn) throw new Error('未登录 139，后面的用例没法跑')

  r = await json('POST', '/api/system/remote', {
    enabled: true,
    allowed_ips: [],
    allowed_hosts: [HOST],
    password: PASSWORD,
  })
  check('开启远程访问（仅域名白名单 + 密码）→ 200', !r.reset && r.status === 200, `${r.status} ${r.text.slice(0, 80)}`)
  via = await proxy(PROXY_PORT)

  const accounts = {
    up: { name: 'diag-del-up', password: 'diag-del-up-pass', root: TMP, permissions: ['read', 'write'] },
    full: {
      name: 'diag-del-full',
      password: 'diag-del-full-pass',
      root: TMP,
      permissions: ['read', 'write', 'overwrite', 'delete'],
    },
    legacy: {
      name: 'diag-del-legacy',
      password: 'diag-del-legacy-pass',
      root: TMP,
      permissions: ['read', 'write', 'overwrite', 'delete'],
    },
    root: {
      name: 'diag-del-root',
      password: 'diag-del-root-pass',
      root: '/',
      permissions: ['read', 'write', 'overwrite', 'delete'],
    },
  }
  const ids = {}
  for (const [key, a] of Object.entries(accounts)) {
    r = await json('POST', '/api/system/accounts', a)
    let id = null
    try {
      id = JSON.parse(r.text)?.id ?? null
    } catch {
      /* 形态问题由断言报告 */
    }
    check(
      `临时账号 ${a.name}（${a.permissions.join(',')}）创建成功`,
      !r.reset && r.status === 200 && !!id,
      `${r.status} ${r.text.slice(0, 80)}`
    )
    if (id) ids[key] = id
  }
  // 账号接口返回的是补齐后的权限表
  r = await json('GET', '/api/system/accounts')
  let views = {}
  try {
    for (const v of JSON.parse(r.text)?.accounts ?? []) views[v.name] = v.permissions
  } catch {
    /* 形态问题由断言报告 */
  }
  check(
    '账号接口：只有 web-manage 的老账号返回补齐后的整条链',
    JSON.stringify(views['diag-del-legacy']) === JSON.stringify(['read', 'write', 'overwrite', 'delete']),
    JSON.stringify(views['diag-del-legacy'])
  )
  check(
    '账号接口：web-delete 账号返回 web, web-upload, web-delete',
    JSON.stringify(views['diag-del-full']) === JSON.stringify(['read', 'write', 'overwrite', 'delete']),
    JSON.stringify(views['diag-del-full'])
  )
  // 账号名 admin 保留
  r = await json('POST', '/api/system/accounts', { name: 'Admin', password: 'x', root: TMP, permissions: ['web'] })
  check(
    '账号名 Admin → 400（保留给主人）',
    !r.reset && r.status === 400 && r.text.includes('保留'),
    `${r.status} ${r.text.slice(0, 60)}`
  )

  const sessionOf = async (a) => {
    const res = await raw('GET', '/api/auth/status', { viaProxy: true, headers: asBasic(a.name, a.password) })
    try {
      return { res, session: JSON.parse(res.text)?.session ?? null }
    } catch {
      return { res, session: null }
    }
  }
  const permsOf = async (a) => JSON.stringify((await sessionOf(a)).session?.permissions ?? null)

  // ---------- 主人（本机直连）准备样本：全在 /cirrus-test/diag-del-<时间戳>/ 里 ----------
  r = await json('POST', '/api/files/mkdir', { path: TEST_PARENT })
  check(
    '专用测试目录 /cirrus-test 就绪（新建或已存在）',
    !r.reset && (r.status === 200 || /已存在|exist/i.test(r.text)),
    `${r.status} ${r.text.slice(0, 60)}`
  )
  let createdTmp = false
  try {
    r = await json('POST', '/api/files/mkdir', { path: TMP })
    createdTmp = !r.reset && r.status === 200
    check('新建自建目录 → 200', createdTmp, `${r.status} ${r.text.slice(0, 60)}`)
    r = await json('POST', '/api/files/mkdir', { path: `${TMP}/sub` })
    check('新建子目录 sub → 200', !r.reset && r.status === 200, `${r.status} ${r.text.slice(0, 60)}`)
    let { res, task } = await uploadAndWait(TMP, [[`${P}seed.txt`, 'v1']])
    check(
      '主人上传样本文件 → 200 且任务成功',
      !res.reset && res.status === 200 && task?.status === 'finished',
      `${res.status} ${res.text.slice(0, 60)} 任务 ${task?.status ?? '无'}${task?.error ? ' ' + task.error : ''}`
    )
    let got = await names(TMP)
    check('样本文件出现在自建目录里', Array.isArray(got) && got.includes(`${P}seed.txt`), String(got))

    // ---------- A. 只上传账号（web + web-upload，没有 web-delete）----------
    console.log('—— A 只上传账号：覆盖闸 ——')
    const A = accounts.up
    check('会话权限 = web, web-upload', (await permsOf(A)) === JSON.stringify(['read', 'write']), await permsOf(A))
    r = await json('POST', '/api/files/mkdir', { path: `${TMP}/${P}u-dir` }, true, asBasic(A.name, A.password))
    check('新建文件夹 → 200（mkdir 归上传权限）', !r.reset && r.status === 200, `${r.status} ${r.text.slice(0, 60)}`)

    const before = await names(TMP)
    let up1 = await upload(TMP, [[`${P}seed.txt`, 'tamper']], { account: A })
    check(
      '上传已存在的名字 → 403 forbidden，提示已有同名条目',
      denied(up1) && /同名/.test(up1.text),
      `${up1.status} ${up1.text.slice(0, 100)}`
    )
    check('被拒的上传没有建出任务', JSON.stringify(await taskIds(A)) === '[]', JSON.stringify(await taskIds(A)))
    got = await names(TMP)
    check('被拒后目录内容没变', JSON.stringify(got) === JSON.stringify(before), `${before?.length} → ${got?.length} 项`)

    let u1 = await uploadAndWait(TMP, [[`${P}u-new.txt`, 'fresh']], { account: A })
    check(
      '上传新名字 → 200 且任务成功',
      !u1.res.reset && u1.res.status === 200 && u1.task?.status === 'finished',
      `${u1.res.status} ${u1.res.text.slice(0, 60)} 任务 ${u1.task?.status ?? '无'}${u1.task?.error ? ' ' + u1.task.error : ''}`
    )
    got = await names(TMP)
    check('新文件出现在目录里', Array.isArray(got) && got.includes(`${P}u-new.txt`), String(got))

    let up2 = await upload(TMP, [[`${P}u-new.txt`, 'again']], { account: A })
    check('自己刚传的文件再传一次（同名）→ 403 forbidden', denied(up2), `${up2.status} ${up2.text.slice(0, 80)}`)

    let up3 = await upload(
      TMP,
      [
        [`${P}u-multi.txt`, 'fresh'],
        [`${P}seed.txt`, 'tamper'],
      ],
      { account: A }
    )
    check('多文件里有一个撞名 → 整个请求 403', denied(up3), `${up3.status} ${up3.text.slice(0, 80)}`)
    got = await names(TMP)
    check('整批被拒：没撞名的那一个也没传', Array.isArray(got) && !got.includes(`${P}u-multi.txt`), String(got))

    let up4 = await upload(TMP, [[`${P}seed.txt`, 'tamper']], { account: A, force: true })
    check('带 force 也不豁免 → 403 forbidden', denied(up4), `${up4.status} ${up4.text.slice(0, 80)}`)

    // 目录上传：文件名带相对子路径。顶层文件夹 sub 已存在，里面是新名字 → 放行，且必须落在 sub 里
    let u2 = await uploadAndWait(TMP, [[`sub/${P}u-in-sub.txt`, 'in sub']], { account: A })
    check(
      '目录上传：顶层文件夹已存在、里面的文件是新名字 → 200 且任务成功',
      !u2.res.reset && u2.res.status === 200 && u2.task?.status === 'finished',
      `${u2.res.status} ${u2.res.text.slice(0, 60)} 任务 ${u2.task?.status ?? '无'}${u2.task?.error ? ' ' + u2.task.error : ''}`
    )
    const inSub = await names(`${TMP}/sub`)
    const inTop = await names(TMP)
    check(
      '目录上传的文件落在子目录 sub 里（不是平铺到目标目录）',
      Array.isArray(inSub) &&
        inSub.includes(`${P}u-in-sub.txt`) &&
        Array.isArray(inTop) &&
        !inTop.includes(`${P}u-in-sub.txt`),
      `sub: ${String(inSub)}；顶层: ${String(inTop)}`
    )
    let up5 = await upload(TMP, [[`sub/${P}u-in-sub.txt`, 'again']], { account: A })
    check('目录上传里子路径同名 → 403 forbidden', denied(up5), `${up5.status} ${up5.text.slice(0, 80)}`)
    // 新的一层子目录（云端还不存在）：里面是新名字 → 放行
    let u3 = await uploadAndWait(TMP, [[`newdir/${P}u-in-new.txt`, 'in new']], { account: A })
    check(
      '目录上传：中间目录云端还没有 → 200 且任务成功',
      !u3.res.reset && u3.res.status === 200 && u3.task?.status === 'finished',
      `${u3.res.status} ${u3.res.text.slice(0, 60)} 任务 ${u3.task?.status ?? '无'}${u3.task?.error ? ' ' + u3.task.error : ''}`
    )

    for (const [label, path, value] of [
      ['rename', '/api/files/rename', { source: `${TMP}/${P}u-new.txt`, target_name: `${P}renamed.txt` }],
      ['move', '/api/files/move', { sources: [`${TMP}/${P}u-new.txt`], target_dir: `${TMP}/sub` }],
      [
        'copy',
        '/api/files/copy',
        { sources: [`${TMP}/${P}u-new.txt`], target_dir: `${TMP}/sub`, allow_file_conflict: true },
      ],
      ['delete', '/api/files/delete', { path: `${TMP}/${P}u-new.txt`, recursive: false }],
    ]) {
      r = await json('POST', path, value, true, asBasic(A.name, A.password))
      check(`${label} → 403 forbidden`, denied(r), `${r.status} ${r.text.slice(0, 60)}`)
    }
    for (const [label, method, path] of [
      ['GET /api/recycle', 'GET', '/api/recycle'],
      ['POST /api/recycle/delete', 'POST', '/api/recycle/delete'],
    ]) {
      r = await json(
        method,
        path,
        method === 'POST' ? { ids: ['nonexistent'] } : undefined,
        true,
        asBasic(A.name, A.password)
      )
      check(`${label} → 403 forbidden`, denied(r), `${r.status} ${r.text.slice(0, 60)}`)
    }
    got = await names(TMP)
    check(
      '被拒的操作一个都没生效（目录内容原样）',
      Array.isArray(got) && got.includes(`${P}u-new.txt`) && !got.includes(`${P}renamed.txt`),
      String(got)
    )

    // ---------- A2. 同一套闸门在两步上传上（新前端先登记、再流式发数据）----------
    console.log('—— A2 只上传账号：登记接口的覆盖闸 ——')
    const outOfScope = (r) => !r.reset && r.status === 403 && r.text.includes('"out_of_scope"')
    const tasksBeforeA2 = (await taskIds(A)).length
    let a1 = await beginStream(TMP, [[`${P}seed.txt`, 'tamper']], { account: A })
    check(
      '登记已存在的名字（大小不同）→ 403 forbidden，提示不能覆盖',
      denied(a1.res) && /同名/.test(a1.res.text) && /不能覆盖/.test(a1.res.text),
      `${a1.res.status} ${a1.res.text.slice(0, 100)}`
    )
    check(
      '被拒的登记没有建出任务',
      (await taskIds(A)).length === tasksBeforeA2,
      `${tasksBeforeA2} → ${(await taskIds(A)).length} 个任务`
    )
    let a2 = await beginStream(TMP, [[`${P}seed.txt`, 'tamper']], { account: A, force: true })
    check('登记带 force 也不豁免 → 403 forbidden', denied(a2.res), `${a2.res.status} ${a2.res.text.slice(0, 80)}`)
    let a3 = await beginStream(
      TMP,
      [
        [`${P}u-b-multi.txt`, 'fresh'],
        [`${P}seed.txt`, 'tamper'],
      ],
      { account: A }
    )
    check('多文件里有一个撞名 → 整个登记 403', denied(a3.res), `${a3.res.status} ${a3.res.text.slice(0, 80)}`)
    got = await names(TMP)
    check('整批被拒：没撞名的那一个也没传', Array.isArray(got) && !got.includes(`${P}u-b-multi.txt`), String(got))
    let a4 = await beginStream(TMP, [[`sub/${P}u-in-sub.txt`, 'xx']], { account: A })
    check('子路径里的同名 → 403 forbidden', denied(a4.res), `${a4.res.status} ${a4.res.text.slice(0, 80)}`)
    // 以 `..` 开头的子路径（独立的点段）才是越界；点段夹在目录名中间的是合法相对路径，
    // 后端会接着去列那个目录，库以「非法或不安全的名称」拒掉——同样不建任务。
    let a5 = await beginStream(TMP, [[`../${P}escape.txt`, 'x']], { account: A })
    check('子路径带点段 → 403 out_of_scope', outOfScope(a5.res), `${a5.res.status} ${a5.res.text.slice(0, 60)}`)
    let a6 = await beginStream('/cirrus-test', [[`${P}escape.txt`, 'x']], { account: A })
    check(
      '目标目录在根文件夹之外 → 403 out_of_scope',
      outOfScope(a6.res),
      `${a6.res.status} ${a6.res.text.slice(0, 60)}`
    )

    // 新名字：登记 200，数据流过去，任务成功，文件落在目录里。
    let a7 = await beginStream(TMP, [[`${P}u-b-new.txt`, 'fresh']], { account: A })
    check(
      '登记新名字 → 200 且任务成功',
      !a7.res.reset && a7.res.status === 200 && a7.task?.status === 'finished',
      `${a7.res.status} ${a7.res.text.slice(0, 80)} 任务 ${a7.task?.status ?? '无'}${a7.task?.error ? ' ' + a7.task.error : ''}`
    )
    got = await names(TMP)
    check('新文件出现在目录里', Array.isArray(got) && got.includes(`${P}u-b-new.txt`), String(got))

    // 同名同大小 = 上次传上去的：不算撞，登记时跳过、不建任务、不碰云端（续传不受闸门影响）。
    const tasksBefore8 = (await taskIds(A)).length
    let a8 = await beginStream(TMP, [[`${P}u-b-new.txt`, 'again']], { account: A })
    check(
      '同名同大小（上次传的）→ 登记成功、全部跳过、不建任务',
      !a8.res.reset &&
        a8.res.status === 200 &&
        a8.plan?.task_id === null &&
        JSON.stringify(a8.plan?.skip) === JSON.stringify([`${P}u-b-new.txt`]),
      `${a8.res.status} ${a8.res.text.slice(0, 100)}`
    )
    check(
      '全部跳过的登记没有建出任务',
      (await taskIds(A)).length === tasksBefore8,
      `${tasksBefore8} → ${(await taskIds(A)).length} 个任务`
    )

    // 任务只认登记它的会话：别的账号拿不到、也喂不进数据。
    let a9 = await beginStream(TMP, [[`${P}u-b-fed.txt`, 'fresh']], { account: A, feedAs: accounts.full })
    check(
      '别的账号拿这个任务 id 喂数据 → 任务不存在（404），数据不收',
      a9.data && a9.data.status === 404 && /不存在/.test(a9.data.text),
      `${a9.data?.status ?? '?'} ${a9.data?.text.slice(0, 60)}`
    )
    // 上面那次没喂进去：任务还在等数据，由登记它的账号重新登记一份、自己喂。
    let a10 = await beginStream(TMP, [[`${P}u-b-fed.txt`, 'fresh']], { account: A })
    check(
      '登记它的账号自己喂数据 → 任务成功',
      a10.task?.status === 'finished',
      `${a10.res.status} 任务 ${a10.task?.status ?? '无'}${a10.task?.error ? ' ' + a10.task.error : ''}`
    )

    // ---------- B. 删除账号（web + web-delete，根 = 自建目录）----------
    console.log('—— B 删除账号 ——')
    const B = accounts.full
    check(
      '会话权限 = web, web-upload, web-delete',
      (await permsOf(B)) === JSON.stringify(['read', 'write', 'overwrite', 'delete']),
      await permsOf(B)
    )
    r = await json(
      'POST',
      '/api/files/rename',
      { source: `${TMP}/${P}u-new.txt`, target_name: `${P}u-renamed.txt` },
      true,
      asBasic(B.name, B.password)
    )
    check('重命名 → 200', !r.reset && r.status === 200, `${r.status} ${r.text.slice(0, 80)}`)
    r = await json(
      'POST',
      '/api/files/move',
      { sources: [`${TMP}/${P}u-renamed.txt`], target_dir: `${TMP}/sub` },
      true,
      asBasic(B.name, B.password)
    )
    check('移动 → 200', !r.reset && r.status === 200, `${r.status} ${r.text.slice(0, 80)}`)
    r = await json(
      'POST',
      '/api/files/copy',
      { sources: [`${TMP}/${P}seed.txt`], target_dir: `${TMP}/sub`, allow_file_conflict: true },
      true,
      asBasic(B.name, B.password)
    )
    check('复制 → 200', !r.reset && r.status === 200, `${r.status} ${r.text.slice(0, 80)}`)
    r = await json(
      'POST',
      '/api/files/delete',
      { path: `${TMP}/sub/${P}u-renamed.txt`, recursive: false },
      true,
      asBasic(B.name, B.password)
    )
    check('删除 → 200', !r.reset && r.status === 200, `${r.status} ${r.text.slice(0, 80)}`)
    let b1 = await uploadAndWait(TMP, [[`${P}seed.txt`, 'v2']], { account: B, force: true })
    check(
      '上传已存在的名字不过闸 → 200 且任务成功',
      !b1.res.reset && b1.res.status === 200 && b1.task?.status === 'finished',
      `${b1.res.status} ${b1.res.text.slice(0, 60)} 任务 ${b1.task?.status ?? '无'}${b1.task?.error ? ' ' + b1.task.error : ''}`
    )
    // 只观察不断言：库的 force 是「让云端给同名新文件分配名字」，不是原地覆盖——看云端实际变成什么
    console.log(
      `观察：带删除权限的账号 force 上传同名后，目录里带样本前缀的条目：${(await names(TMP))?.filter((n) => n.startsWith(P)).join(' ')}`
    )
    r = await raw('GET', '/api/recycle', { viaProxy: true, headers: asBasic(B.name, B.password) })
    check('回收站但根不是 / → 403 forbidden', denied(r), `${r.status} ${r.text.slice(0, 60)}`)

    // ---------- C. 老账号（配置里只有 web-manage）----------
    console.log('—— C 老账号（web-manage 兼容）——')
    const C = accounts.legacy
    const cPerms = await permsOf(C)
    check('会话权限含 web-delete 与 web-upload', /"delete"/.test(cPerms) && /"write"/.test(cPerms), cPerms)
    r = await json(
      'POST',
      '/api/files/delete',
      { path: `${TMP}/${P}u-dir`, recursive: true },
      true,
      asBasic(C.name, C.password)
    )
    check('删除目录 → 200（行为不变）', !r.reset && r.status === 200, `${r.status} ${r.text.slice(0, 80)}`)
    let c1 = await upload(TMP, [[`${P}seed.txt`, 'v3']], { account: C, force: true })
    check('上传已存在的名字不过闸 → 200', !c1.reset && c1.status === 200, `${c1.status} ${c1.text.slice(0, 60)}`)
    if (c1.status === 200) await waitTask(JSON.parse(c1.text).task_id, C)

    // ---------- D. 根是 / 的删除账号：回收站可用（只读列举，不打印内容）----------
    console.log('—— D 回收站（根 = /）——')
    const D = accounts.root
    r = await raw('GET', '/api/recycle', { viaProxy: true, headers: asBasic(D.name, D.password) })
    let recycleItems = null
    try {
      recycleItems = JSON.parse(r.text)?.items ?? null
    } catch {
      /* 形态问题由断言报告 */
    }
    check(
      '有 web-delete 且根是 / → GET /api/recycle 200',
      !r.reset && r.status === 200 && Array.isArray(recycleItems),
      `${r.status} ${recycleItems === null ? '形态不符' : `共 ${recycleItems.length} 条`}`
    )
  } finally {
    // ---------- 清理云端：自建目录移入回收站，再按「id + 名字前缀」彻底删掉自己的条目 ----------
    if (createdTmp) {
      try {
        r = await json('POST', '/api/files/delete', { path: TMP, recursive: true })
        console.log(`清理：删除自建目录 ${r.status} ${r.text.slice(0, 60)}`)
        const t0 = Date.now()
        let mine = []
        // 回收站条目可能晚几秒才出现：轮询到「自建目录本体出现」或超时
        while (Date.now() - t0 < 60_000) {
          mine = []
          let cursor = null
          for (let page = 0; page < 20; page++) {
            const q = cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''
            const res = await json('GET', `/api/recycle?limit=100${q}`)
            if (res.status !== 200) break
            for (const x of JSON.parse(res.text)?.items ?? []) {
              if (x.name === TMP_NAME || x.name.startsWith(P)) mine.push(x)
            }
            cursor = JSON.parse(res.text)?.next_cursor
            if (!cursor) break
          }
          if (mine.some((x) => x.name === TMP_NAME) || Date.now() - t0 > 50_000) break
          await sleep(2000)
        }
        for (let i = 0; i < mine.length; i += 100) {
          const res = await json('POST', '/api/recycle/delete', { ids: mine.slice(i, i + 100).map((x) => x.id) })
          if (res.status !== 200) console.log(`清理：彻底删除回收站条目 ${res.status} ${res.text.slice(0, 60)}`)
        }
        const left = (await names(TEST_PARENT)) ?? []
        check(
          '自建目录已从 /cirrus-test 清除',
          !left.includes(TMP_NAME),
          String(left.filter((n) => n.startsWith('diag-del-')))
        )
        check(
          '回收站里自己的条目已彻底删除',
          mine.length >= 1,
          `彻底删除 ${mine.length} 个（前缀 ${P}* 与 ${TMP_NAME}）`
        )
      } catch (e) {
        check('清理云端临时目录 / 回收站', false, `${String(e).slice(0, 200)}；需要人工检查 ${TMP} 与回收站里的 ${P}*`)
      }
    }
    await teardown()
  }
} catch (e) {
  check('脚本执行中断', false, String(e).slice(0, 300))
  await teardown()
}

console.log(`\n合计 ${total} 项，失败 ${failed} 项`)
process.exit(failed > 0 || total === 0 ? 1 : 0)
