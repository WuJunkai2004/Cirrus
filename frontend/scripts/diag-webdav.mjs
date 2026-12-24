// 一次性端到端：WebDAV 服务（挂在主服务的 /dav 路径下，没有独立监听、没有独立端口）。
// 覆盖：设置接口契约 / 账号增删改 / 认证（realm 是 Cirrus WebDAV）/ OPTIONS 能力探测 /
// 读 / 写全套 / 只读账号 / 爬出 /dav 前缀的路径 / Destination 前缀 / 远程白名单闸门对 /dav
// 生效（只读检查）/ 限速 / 服务开关与关闭时的 404。
//
// 会对真实云端产生副作用：新建一个云端临时目录并在里面读写小文件，结束时把临时目录移入云盘
// 回收站，再按「名字前缀」只彻底删除本脚本自己的条目。脚本自建一个临时账号（名字带随机后缀，
// 根目录 = 这个临时目录，可写），所有认证 / 读写检查全部用它；账号看到的 / 就是临时目录，
// 因此所有写操作天然落在临时目录里。
//
// 红线：绝不修改或删除不是自己建的账号（真实配置里可能有别的账号，一概不碰）；绝不
// PUT /api/system/remote（远程访问是用户的真实设置，这里只 GET 它）；「预期被拒绝的破坏性
// 请求」（DELETE 账号根、目标指向账号根的 COPY / MOVE 等）不在这里发——那类断言只由脱网
// 单测保证，对真实云盘发这种请求一旦没被拒绝就是事故。
//
// 前置：调试服务运行在 CIRRUS_API（默认 http://127.0.0.1:13900）且已登录 139；WebDAV 地址
// 是 <API>/dav。结束时把 enabled 恢复成开始时的值，并删除临时账号。限速段会把 127.0.0.1 对
// WebDAV 认证封 10 分钟，因此刻意排在所有需要正确密码的用例之后。
import { readFileSync } from 'node:fs'
import net from 'node:net'
import { networkInterfaces } from 'node:os'
import { join } from 'node:path'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const BASE = `${API}/dav`
// 用户实例的配置文件（「密码没有明文落盘」检查用）：目录与后端一致——CIRRUS_CONFIG_DIR，没设则 %APPDATA%\cirrus
const CONFIG_TOML = join(process.env.CIRRUS_CONFIG_DIR ?? join(process.env.APPDATA, 'cirrus'), 'config.toml')
const mainPort = Number(new URL(API).port)
const TS = Date.now().toString(36)
// 云端临时目录：专用测试目录 /cirrus-test/ 下的一个目录，当临时账号的根目录（云盘路径）
const TMP = `/cirrus-test/cirrus-webdav-test-${TS}`
const TMP_PARENT = '/cirrus-test'
const TMP_NAME = TMP.slice(TMP.lastIndexOf('/') + 1)
const USER = `diag-${TS}`
const PASS = `diag-${TS}-${Math.random().toString(36).slice(2, 10)}`
// 临时目录里的条目统一带本次运行唯一的前缀：清理回收站时按前缀匹配，绝不碰别的条目
const IN = `d${TS}-`
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const results = []
const skipped = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}
/** 真机上没法构造的前提（如「无账号时开启被拒」，真实配置里通常已有账号）：记为跳过 */
const skip = (name, reason) => {
  skipped.push(name)
  console.log(`SKIP  ${name}  ${reason}`)
}
const auth = (user = USER, pass = PASS) => 'Basic ' + Buffer.from(`${user}:${pass}`).toString('base64')
const url = (path) => BASE + path.split('/').map(encodeURIComponent).join('/')
const dav = async (method, path, { headers = {}, body, timeout = 90_000, user, pass } = {}) => {
  const res = await fetch(url(path), {
    method,
    headers: { ...(user === null ? {} : { Authorization: auth(user, pass) }), ...headers },
    body,
    signal: AbortSignal.timeout(timeout),
  })
  const buf = Buffer.from(await res.arrayBuffer())
  return { status: res.status, headers: res.headers, buf, text: buf.toString('utf8') }
}
/** 解析 multistatus：每个 response 的 href / 状态 / 长度 / 是否目录 */
function parseMultistatus(xml) {
  const out = []
  const re = /<(\w+:)?response>[\s\S]*?<\/\1response>/g
  for (const m of xml.matchAll(re)) {
    const block = m[0]
    const href = (block.match(/<(\w+:)?href>([^<]*)<\/\1href>/) ?? [])[2] ?? ''
    const status = Number((block.match(/<(\w+:)?status>HTTP\/1\.1 (\d+)/) ?? [])[2] ?? 0)
    const len = (block.match(/<(\w+:)?getcontentlength>(\d+)</) ?? [])[2]
    out.push({
      path: decodeURIComponent(href.replace(/&amp;/g, '&')).replace(/^https?:\/\/[^/]+/, ''),
      status,
      length: len === undefined ? null : Number(len),
      isDir: /<(\w+:)?collection[\s/>]/.test(block),
    })
  }
  return out
}
const propfind = async (path, depth = '1', opts = {}) => dav('PROPFIND', path, { headers: { Depth: depth }, ...opts })
/** 云端的移动 / 复制是异步任务，列表可能晚一两秒才更新 */
async function until(fn, { tries = 12, gap = 1000 } = {}) {
  let last
  for (let i = 0; i < tries; i++) {
    try {
      last = await fn()
      if (last) return last
    } catch (e) {
      last = null
    }
    await sleep(gap)
  }
  return last
}
/** 主服务 REST：统一解析成 {status, json} */
const api = async (method, path, body) => {
  const res = await fetch(API + path, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(120_000),
  })
  const text = await res.text()
  let json
  try {
    json = JSON.parse(text)
  } catch {
    // 不是统一的 {code, message}：把原文带出来，方便发现这类回归
    json = { raw: text.slice(0, 200) }
  }
  return { status: res.status, json }
}
const listCloud = async (dirPath) =>
  (await api('GET', `/api/files/list?path=${encodeURIComponent(dirPath)}&page=1&page_size=500`)).json?.items ?? []
const getWebdav = () => api('GET', '/api/system/webdav')
const setWebdav = (body) => api('POST', '/api/system/webdav', body)
const getAccounts = () => api('GET', '/api/system/accounts')
const postAccount = (body) => api('POST', '/api/system/accounts', body)
const patchAccount = (id, body) => api('POST', '/api/system/accounts/update', { id, ...body })
const deleteAccount = (id) => api('POST', '/api/system/accounts/delete', { id })
/**
 * 裸 socket 原样发一段 HTTP/1.1 请求文本，读回全部字节。HTTP 客户端（fetch）会把
 * `/dav/..` 这样的路径先规范化掉，「爬出前缀」「非回环闸门」这两类检查必须原样发出。
 */
function rawTo(host, port, requestText) {
  return new Promise((resolve) => {
    const sock = net.connect({ host, port })
    const chunks = []
    let done = false
    const finish = (extra) => {
      if (done) return
      done = true
      sock.destroy()
      resolve({ text: Buffer.concat(chunks).toString('latin1'), ...extra })
    }
    sock.on('connect', () => sock.write(requestText))
    sock.on('data', (c) => chunks.push(c))
    sock.on('error', (e) => finish({ error: e.code }))
    sock.on('close', () => finish({}))
    setTimeout(() => finish({ timeout: true }), 8000).unref()
  })
}
/** 从响应字节里解析状态行；分离出响应体（被重置时整段为空）。 */
function splitResponse(text) {
  const status = Number(text.match(/^HTTP\/1\.[01] (\d{3})/)?.[1] ?? 0)
  const body = text.split('\r\n\r\n').slice(1).join('\r\n\r\n')
  return { status, body }
}

// 当前设置的本地镜像（PUT 只认 enabled）；成功后才更新镜像
let cfg = { enabled: false }
const update = async (patch) => {
  const r = await setWebdav({ ...cfg, ...patch })
  if (r.status === 200) cfg = { ...cfg, ...patch }
  return r
}

let userId = null
let init = null // 开始时的 WebDAV 设置（只有 enabled）与账号列表
try {
  // ---------- 0. 准备：记录初始状态、建临时目录与临时账号 ----------
  console.log('\n[0 准备]')
  init = (await getWebdav()).json
  const accounts0 = await getAccounts()
  if (!init || typeof init.enabled !== 'boolean' || !Array.isArray(accounts0.json?.accounts)) {
    throw new Error(
      `设置 / 账号接口形态不对：webdav=${JSON.stringify(init)} accounts=${JSON.stringify(accounts0.json)?.slice(0, 120)}`
    )
  }
  cfg = { enabled: !!init.enabled }
  check('记录初始设置与账号列表', true, `enabled=${cfg.enabled}，已有账号 ${accounts0.json.accounts.length} 个`)

  // 专用测试目录没有就建（已存在时后端回 409、忽略）
  await api('POST', '/api/files/mkdir', { path: '/cirrus-test' })
  const mk = await api('POST', '/api/files/mkdir', { path: TMP })
  check('云端临时目录已创建（账号根目录）', mk.status === 200, `${mk.status} ${mk.json?.message ?? mk.json?.raw ?? ''}`)
  if (mk.status !== 200) throw new Error('云端临时目录创建失败，无法继续')

  const created = await postAccount({
    name: USER,
    password: PASS,
    root: TMP,
    permissions: ['read', 'write', 'overwrite', 'delete'],
  })
  userId = created.json?.id ?? null
  check('临时账号创建成功', created.status === 200 && !!userId, `${created.status} ${JSON.stringify(created.json)}`)
  if (created.status !== 200 || !userId) throw new Error('临时账号创建失败，无法继续')
  check(
    '账号响应的形状：只给 password_set、不回传密码',
    ['id', 'name', 'root', 'permissions', 'password_set'].every((k) => k in created.json) &&
      created.json.password === undefined,
    JSON.stringify(created.json)
  )
  check('账号根目录已记录为临时目录', created.json.root === TMP, created.json.root)
  check(
    '临时账号带读写权限（四级完整）',
    JSON.stringify(created.json.permissions) === JSON.stringify(['read', 'write', 'overwrite', 'delete']),
    JSON.stringify(created.json.permissions)
  )

  // ---------- A. 设置接口 ----------
  console.log('\n[A 设置接口]')
  const g0 = (await getWebdav()).json
  check(
    'GET /api/system/webdav 返回契约形状：只有 enabled',
    ['enabled'].every((k) => k in g0) &&
      ['public', 'port', 'users', 'urls', 'running', 'error', 'username', 'read_only', 'password_set'].every(
        (k) => !(k in g0)
      ),
    JSON.stringify(g0)
  )
  const accs0 = (await getAccounts()).json
  check(
    '账号列表的形状（GET /api/system/accounts）',
    (accs0.accounts ?? []).every((a) => ['id', 'name', 'root', 'permissions', 'password_set'].every((k) => k in a)),
    JSON.stringify(accs0.accounts?.[0] ?? null)
  )

  // 「预期被拒」的请求只带无害载荷：就算校验回归、账号真被建出来，也只是一个根在临时目录里、
  // 只读、强密码的账号，并且当场删掉
  const r1 = await postAccount({ name: 'a:b', password: PASS, root: TMP, permissions: ['read'] })
  check('账号含冒号被拒绝', r1.status === 400, `${r1.status} ${r1.json.message ?? ''}`)
  if (r1.status !== 400 && r1.json?.id) await deleteAccount(r1.json.id)
  // 设置接口只认 enabled：请求里多出来的旧字段（独立监听时代的 public / port、
  // 更早的主账号字段）必须被忽略
  const rExtra = await setWebdav({
    enabled: false,
    public: false,
    port: 70000,
    username: 'ghost',
    password: 'x',
    read_only: true,
  })
  check(
    'PUT 忽略旧字段（public / port / 主账号字段），响应只有 enabled',
    rExtra.status === 200 &&
      rExtra.json.enabled === false &&
      ['public', 'port', 'username', 'read_only', 'running', 'error', 'users', 'urls'].every(
        (k) => !(k in rExtra.json)
      ),
    JSON.stringify(rExtra.json)
  )
  if ((accs0.accounts ?? []).filter((a) => a.permissions.includes('read')).length === 0) {
    const r0 = await setWebdav({ enabled: true })
    check(
      '没有 WebDAV 账号时开启被拒绝',
      r0.status === 400 && r0.json.message === '开启服务需要先添加 WebDAV 账号',
      `${r0.status} ${r0.json.message ?? ''}`
    )
  } else {
    skip('没有 WebDAV 账号时开启被拒绝', `开始时已有带 WebDAV 权限的账号，真机无法构造`)
  }

  const r4 = await update({ enabled: true })
  check('开启成功', r4.status === 200 && r4.json?.enabled === true, `${r4.status} ${JSON.stringify(r4.json)}`)
  check('密码没有明文落盘', !/password\s*=/.test(readFileSync(CONFIG_TOML, 'utf8').replace(/password_hash/g, '')))

  // ---------- B. 认证 ----------
  console.log('\n[B 认证]')
  const o0 = await dav('OPTIONS', '/', { user: null })
  check('OPTIONS /dav/ 免凭据 → 200', o0.status === 200, `${o0.status}`)
  const davHeader = (o0.headers.get('dav') ?? '').split(',').map((s) => s.trim())
  check(
    'OPTIONS 声明 DAV 1,2,3',
    ['1', '2', '3'].every((c) => davHeader.includes(c)),
    o0.headers.get('dav')
  )
  // 能力探测一律由不挂云盘的兜底处理器应答（见 [C 读]）：根路径的方法集固定，
  // 与账号无关；账号根上没有 MOVE / DELETE
  const rootAllow = o0.headers.get('allow') ?? ''
  check(
    '根路径 OPTIONS 有 PROPFIND / COPY / LOCK / UNLOCK、没有 MOVE / DELETE',
    ['PROPFIND', 'COPY', 'LOCK', 'UNLOCK'].every((m) => rootAllow.includes(m)) &&
      !rootAllow.includes('MOVE') &&
      !rootAllow.includes('DELETE'),
    rootAllow
  )
  const o1 = await dav('OPTIONS', '/a/b', { user: null })
  const subAllow = o1.headers.get('allow') ?? ''
  check(
    '子路径 OPTIONS /dav/a/b 免凭据 → 200，方法集比根多 MOVE / DELETE',
    o1.status === 200 && ['MOVE', 'DELETE', 'PROPFIND', 'COPY', 'LOCK', 'UNLOCK'].every((m) => subAllow.includes(m)),
    `${o1.status} ${subAllow}`
  )
  const p0 = await propfind('/', '0', { user: null })
  check(
    '无凭据 PROPFIND → 401，realm 是 Cirrus WebDAV',
    p0.status === 401 && /basic realm="Cirrus WebDAV"/i.test(p0.headers.get('www-authenticate') ?? ''),
    `${p0.status} ${p0.headers.get('www-authenticate')}`
  )
  const p1 = await propfind('/', '0', { pass: 'wrong' })
  check('错密码 → 401', p1.status === 401, `${p1.status}`)
  const p2 = await propfind('/', '0', { user: 'nobody' })
  check('错账号 → 401', p2.status === 401, `${p2.status}`)
  const p3 = await propfind('/', '0')
  check('正确凭据 → 207（账号根目录 = 临时目录）', p3.status === 207, `${p3.status}`)

  // ---------- S. 样本（写进账号根目录，供读 / 写检查用） ----------
  console.log('\n[S 样本]')
  const payload = Buffer.from(`cirrus webdav diag ${TS}\n`.repeat(300))
  const payload2 = Buffer.from(`覆盖后的内容 ${TS}\n`.repeat(100))
  const smallBody = Buffer.from('cirrus diag small sample')
  const bigName = `${IN}big.txt`
  const smallName = `${IN}small.txt`
  const cnName = `${IN}样本-中文.txt`
  const subName = `${IN}sub`
  const put0 = await dav('PUT', `/${bigName}`, { body: payload })
  check('样本大文件 PUT 成功', [201, 204].includes(put0.status), `${put0.status} ${put0.text.slice(0, 120)}`)
  const put0s = await dav('PUT', `/${smallName}`, { body: smallBody })
  check('样本小文件 PUT 成功', [201, 204].includes(put0s.status), `${put0s.status}`)
  const put0c = await dav('PUT', `/${cnName}`, { body: Buffer.from(`中文内容 ${TS}\n`) })
  check('中文名样本 PUT 成功', [201, 204].includes(put0c.status), `${put0c.status}`)
  check('样本子目录 MKCOL → 201', (await dav('MKCOL', `/${subName}`)).status === 201)

  // ---------- C. 读 ----------
  console.log('\n[C 读]')
  // 账号根列表（含自身一项）与 REST 列表（临时目录下的样本）都可能因云端滞后慢半拍，轮询到位
  const d1 = await until(async () => {
    const l = parseMultistatus((await propfind('/', '1')).text)
    return l.length >= 5 ? l : null
  })
  check(
    '根目录 PROPFIND 返回全部样本（含自身）',
    Array.isArray(d1) && d1.length === 5 && d1[0]?.isDir,
    `dav=${d1?.length} 项`
  )
  check(
    'PROPFIND 的 href 带 /dav 前缀',
    (d1 ?? []).every((e) => e.path === '/dav/' || e.path.startsWith('/dav/')),
    (d1 ?? [])
      .map((e) => e.path)
      .slice(0, 3)
      .join(' ')
  )
  const items = await until(async () => {
    const l = await listCloud(TMP)
    return l.length >= 4 ? l : null
  })
  check('REST 列表同样能看到样本', (items ?? []).length === 4, `rest=${items?.length} 项`)
  const names = new Set((d1 ?? []).slice(1).map((e) => e.path.replace(/\/+$/, '').split('/').pop()))
  check(
    '目录条目数与 REST 一致',
    (d1 ?? []).length === (items ?? []).length + 1,
    `dav=${(d1 ?? []).length - 1} rest=${(items ?? []).length}`
  )
  check(
    '中文名往返无损',
    (items ?? []).every((i) => names.has(i.name)),
    (items ?? [])
      .filter((i) => !names.has(i.name))
      .map((i) => i.name)
      .join(' ')
  )
  const sizes = new Map(
    (d1 ?? []).filter((e) => !e.isDir).map((e) => [e.path.replace(/\/+$/, '').split('/').pop(), e.length])
  )
  check(
    '文件长度与 REST 一致',
    (items ?? []).filter((i) => i.kind === 'file').every((i) => sizes.get(i.name) === i.size)
  )
  const dirs = new Map((d1 ?? []).slice(1).map((e) => [e.path.replace(/\/+$/, '').split('/').pop(), e.isDir]))
  check(
    '目录 / 文件类型正确',
    (items ?? []).every((i) => dirs.get(i.name) === (i.kind === 'dir'))
  )

  const f = `/${bigName}`
  const rangeEnd = Math.min(4095, payload.length - 1)
  const g1 = await dav('GET', f, { headers: { Range: `bytes=0-${rangeEnd}` } })
  check(
    'Range 请求 → 206',
    g1.status === 206 && g1.buf.length === rangeEnd + 1,
    `${g1.status} len=${g1.buf.length} content-range=${g1.headers.get('content-range')}`
  )
  const g2 = await dav('GET', f, { headers: { Range: 'bytes=1000-1099' } })
  check(
    '分段内容与整段一致',
    g2.status === 206 && g2.buf.equals(g1.buf.subarray(1000, 1100)),
    `${g2.status} len=${g2.buf.length}`
  )
  const g3 = await dav('HEAD', f)
  check(
    'HEAD 返回正确长度',
    g3.status === 200 && Number(g3.headers.get('content-length')) === payload.length,
    `${g3.status} ${g3.headers.get('content-length')}/${payload.length}`
  )
  const g4 = await dav('GET', `/${smallName}`)
  check(
    '整文件下载内容一致',
    g4.status === 200 && g4.buf.equals(smallBody),
    `${g4.status} len=${g4.buf.length}/${smallBody.length}`
  )
  const g5 = await propfind('/不存在-的-目录/x.txt', '0')
  check('不存在的路径 → 404', g5.status === 404, `${g5.status}`)
  const g6 = await propfind(f, '0')
  check(
    'PROPFIND 单个文件 → 207 且带 etag / 长度',
    g6.status === 207 && /getetag/.test(g6.text) && parseMultistatus(g6.text)[0]?.length === payload.length,
    `${g6.status} ${parseMultistatus(g6.text)[0]?.length}/${payload.length}`
  )
  // OPTIONS 不校验凭据，一律由不挂云盘的兜底处理器应答：已存在的目录、已存在的文件、
  // 不存在的路径、带不带凭据，拿到的方法集都一样——未认证的客户端探不出路径是否存在
  const allowOf = async (path, opts = {}) => (await dav('OPTIONS', path, opts)).headers.get('allow') ?? ''
  const allows = [
    await allowOf(`/${subName}`),
    await allowOf(f),
    await allowOf('/__cirrus_not_there__/'),
    await allowOf(f, { user: null }),
  ]
  check(
    'OPTIONS 的方法集与路径是否存在、是否带凭据都无关',
    allows.every((a) => a === allows[0]),
    allows.join(' | ')
  )

  // ---------- D. 写 ----------
  console.log('\n[D 写]')
  const put2 = await dav('PUT', f, { body: payload2 })
  check('PUT 覆盖已有文件成功', [201, 204].includes(put2.status), `${put2.status} ${put2.text.slice(0, 160)}`)
  const get2 = await until(async () => {
    const r = await dav('GET', f)
    return r.status === 200 && r.buf.equals(payload2) ? r : null
  })
  check('覆盖后读回新内容', !!get2, get2 ? '' : `len=${(await dav('GET', f)).buf.length}`)
  const dup = parseMultistatus((await propfind('/', '1')).text).filter((e) => e.path.includes(bigName))
  check('覆盖没有产生副本', dup.length === 1, `${dup.length} 个 ${bigName}`)
  // Destination 必须带 /dav 前缀（路径或完整 URL 都行）：url() 拼出的就是带前缀的完整 URL
  const copyName = `${IN}copy.txt`
  const destUrl = url(`/${copyName}`)
  check('COPY 的 Destination 是带 /dav 前缀的完整 URL', destUrl.startsWith(`${API}/dav/`), destUrl)
  const cp1 = await dav('COPY', f, { headers: { Destination: destUrl } })
  check('COPY（带前缀完整 URL）→ 201/204', [201, 204].includes(cp1.status), `${cp1.status} ${cp1.text.slice(0, 120)}`)
  const cp2 = await until(async () => {
    const r = await dav('GET', `/${copyName}`)
    return r.status === 200 && r.buf.equals(payload2) ? r : null
  })
  check('COPY 的内容一致', !!cp2)
  const movedName = `${IN}moved.txt`
  const mv1 = await dav('MOVE', `/${copyName}`, { headers: { Destination: url(`/${movedName}`) } })
  check('MOVE → 201/204', [201, 204].includes(mv1.status), `${mv1.status} ${mv1.text.slice(0, 120)}`)
  const mvOk = await until(
    async () => (await dav('PROPFIND', `/${movedName}`, { headers: { Depth: '0' } })).status === 207
  )
  check('MOVE 后目标可访问', !!mvOk)
  const mvGone = await until(
    async () => (await dav('PROPFIND', `/${copyName}`, { headers: { Depth: '0' } })).status === 404
  )
  check('MOVE 后源已不存在', !!mvGone)
  const insideName = `${IN}inside.txt`
  const mv2 = await dav('MOVE', `/${movedName}`, { headers: { Destination: url(`/${subName}/${insideName}`) } })
  check('跨目录 MOVE → 201/204', [201, 204].includes(mv2.status), `${mv2.status} ${mv2.text.slice(0, 120)}`)
  const ro1 = await propfind(`/${subName}/${insideName}`, '0')
  check('跨目录 MOVE 后目标存在', ro1.status === 207, ro1.status)
  const del1 = await dav('DELETE', `/${subName}/${insideName}`)
  check('DELETE 文件 → 204', del1.status === 204, `${del1.status}`)
  check('DELETE 后 → 404', (await propfind(`/${subName}/${insideName}`, '0')).status === 404)
  // 「删目录是一次整体调用」不在这里断言：它靠读服务端日志，而日志在这个运行方式下有缓冲。
  // 这条性质由脱网单测锁定（webdav/mod.rs 的 delete_on_collection_is_a_single_remove_dir）。
  const del2 = await dav('DELETE', `/${subName}`)
  check('DELETE 子目录 → 204', del2.status === 204, `${del2.status}`)
  const gone = await until(async () => (await propfind(`/${subName}`, '0')).status === 404)
  check('子目录删除后 → 404', !!gone)
  // 账号根目录上的 DELETE /（根目录保护）、目标指向根的 COPY / MOVE 不在这里测：对真实云盘发
  // 「预期被拒绝」的破坏性请求不是验收手段，见 webdav/mod.rs 的 rejects_destructive_requests_
  // targeting_root 等脱网单测。

  // ---------- E. 只读（经账号接口切换） ----------
  console.log('\n[E 只读]')
  const ro = await patchAccount(userId, { permissions: ['read'] })
  check(
    '账号切成只读（只剩 read）',
    ro.status === 200 && JSON.stringify(ro.json.permissions) === JSON.stringify(['read']),
    `${ro.status} ${JSON.stringify(ro.json)}`
  )
  const roSt = (await getAccounts()).json
  check(
    'GET /api/system/accounts 里的账号权限同步',
    (roSt.accounts ?? []).some((a) => a.id === userId && JSON.stringify(a.permissions) === JSON.stringify(['read'])),
    JSON.stringify((roSt.accounts ?? []).find((a) => a.id === userId) ?? null)
  )
  const roPut = await dav('PUT', `/${IN}ro.txt`, { body: 'x' })
  check('只读时 PUT 被拒绝', roPut.status === 405, `${roPut.status}`)
  check('只读时 MKCOL 被拒绝', (await dav('MKCOL', `/${IN}ro-dir`)).status === 405)
  check('只读时 PROPFIND 正常', (await propfind('/', '0')).status === 207)
  check('只读时 GET 正常', (await dav('GET', f)).status === 200)
  const roLeak = (await listCloud(TMP)).some((i) => i.name === `${IN}ro.txt`)
  check('只读没有在云端留下文件', !roLeak)
  const roBack = await patchAccount(userId, { permissions: ['read', 'write', 'overwrite', 'delete'] })
  check(
    '切回可写（补回完整四级）',
    roBack.status === 200 &&
      JSON.stringify(roBack.json.permissions) === JSON.stringify(['read', 'write', 'overwrite', 'delete']),
    `${roBack.status}`
  )
  if (roLeak) await dav('DELETE', `/${IN}ro.txt`)

  // ---------- 前缀转义与 Destination（/dav 特有） ----------
  console.log('\n[/dav 前缀转义]')
  // 裸 socket 原样发出：fetch 会先把 `..` 规范化掉，测不到原始路径
  for (const target of ['/dav/..', '/dav/../x', '/dav/%2e%2e']) {
    const res = splitResponse(
      (
        await rawTo(
          '127.0.0.1',
          mainPort,
          `PROPFIND ${target} HTTP/1.1\r\nHost: 127.0.0.1:${mainPort}\r\nDepth: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n`
        )
      ).text
    )
    check(
      `爬出前缀的路径 ${target} → 4xx 空体、不是 HTML`,
      res.status >= 400 && res.status < 500 && res.body === '' && !/<html/i.test(res.body),
      `状态 ${res.status} 字节=${res.body.length}`
    )
  }
  // Destination 不带前缀：dav-server 解析 Destination 时要求带 /dav 前缀
  // （DavPath::from_str_and_prefix → set_prefix 不匹配 → DavError::IllegalPath），
  // 实测回 502 Bad Gateway，请求不进文件系统层；目标没有被创建。载荷无害：
  // 就算意外放行，也只会复制进临时账号自己的根目录。
  const npName = `${IN}no-prefix.txt`
  const np = await dav('COPY', f, { headers: { Destination: `/${npName}` } })
  check(
    'COPY 的 Destination 不带 /dav 前缀 → 502（请求被拒、不进文件系统）',
    np.status === 502,
    `${np.status} ${np.text.slice(0, 80)}`
  )
  await sleep(2500)
  check('不带前缀的目标没有被创建', (await propfind(`/${npName}`, '0')).status === 404)

  // ---------- F. 远程白名单闸门对 /dav 生效（只读检查） ----------
  // 只 GET /api/system/remote，绝不 PUT 它（那是用户的真实设置）。远程访问开启时主服务绑
  // 0.0.0.0（设置接口不再提供地址列表，改用本机网卡的非回环 IPv4）：从本机向它连，对端 IP
  // 就是本机的非回环地址，不算本机直连。Host 用一个确定不在域名白名单里的名字，结论就不依赖
  // IP 白名单的内容：IP 不合格的在 accept 后立刻重置，IP 合格的在读完请求头后重置——两种都是
  // 一个 HTTP 字节都收不到，且错误是 ECONNRESET（不是「连不上」：连不上说明地址不通，不能算
  // 闸门生效）。
  console.log('\n[F 远程白名单闸门对 /dav 生效（只读）]')
  const fName = '非回环来源打 /dav/ → 连接被重置、读不到任何 HTTP 字节'
  const F_HOST = 'cirrus-diag.invalid'
  const remoteNow = await api('GET', '/api/system/remote')
  const lanAddrs = Object.values(networkInterfaces())
    .flat()
    .filter((n) => n && !n.internal && n.family === 'IPv4')
    .map((n) => n.address)
  if (remoteNow.status !== 200 || remoteNow.json?.enabled !== true) {
    skip(fName, `远程访问未开启（enabled=${remoteNow.json?.enabled ?? '?'}），非回环地址本就连不上主服务`)
  } else if (!lanAddrs.length) {
    skip(fName, '本机没有非回环 IPv4 地址，无法构造')
  } else if ((remoteNow.json.allowed_hosts ?? []).some((h) => h.toLowerCase() === F_HOST)) {
    skip(fName, `${F_HOST} 在域名白名单里，构造不出不合格的来源`)
  } else {
    const res = await rawTo(
      lanAddrs[0],
      mainPort,
      `PROPFIND /dav/ HTTP/1.1\r\nHost: ${F_HOST}:${mainPort}\r\nAuthorization: ${auth()}\r\nDepth: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n`
    )
    check(
      `非回环来源（${lanAddrs[0]}）+ 非白名单 Host 打 /dav/ → 连接被重置、读不到任何 HTTP 字节`,
      res.error === 'ECONNRESET' && res.text.length === 0,
      `error=${res.error ?? '-'} 收到字节=${res.text.length}`
    )
  }

  // ---------- G. 限速（最后跑：会把 127.0.0.1 对 WebDAV 认证封 10 分钟） ----------
  console.log('\n[G 限速]')
  let lastStatus = 0
  for (let i = 0; i < 12; i++) lastStatus = (await propfind('/', '0', { pass: `wrong-${i}` })).status
  const blocked = await propfind('/', '0')
  check('连续失败后被限流', blocked.status === 429, `最后一次错密码=${lastStatus} 之后正确密码=${blocked.status}`)
  // 关掉再开启（账号不变）：重新构建的认证快照不带旧限流表；关闭期间 /dav 一律 404 空体
  const gOff = await update({ enabled: false })
  const off404 = await dav('GET', '/', { user: null })
  check(
    '关闭服务后 GET /dav/ → 404 空体、不是 HTML',
    gOff.status === 200 && off404.status === 404 && off404.buf.length === 0 && !/<html/i.test(off404.text),
    `off=${gOff.status} get=${off404.status} len=${off404.buf.length}`
  )
  await update({ enabled: true })
  check('重新开启后限流状态清零', (await propfind('/', '0')).status === 207, `off=${gOff.status}`)
} catch (e) {
  check('脚本执行中断', false, e instanceof Error ? (e.stack ?? e.message) : String(e))
} finally {
  // 收尾（每步尽力而为、互不影响）：恢复设置 → 删临时账号 → 清云端临时目录与回收站残留
  console.log('\n[收尾]')
  // 1. 设置恢复成开始时的值（临时账号此时还在，即使恢复成开启也能过「至少一个 WebDAV 账号」校验）
  try {
    const want = { enabled: !!init?.enabled }
    const r = await setWebdav(want)
    const now = (await getWebdav()).json
    check(
      '设置已恢复',
      r.status === 200 && now.enabled === want.enabled && Object.keys(now).sort().join() === 'enabled',
      `${r.status} enabled=${now.enabled} keys=${JSON.stringify(Object.keys(now))}`
    )
  } catch (e) {
    check('恢复设置', false, String(e))
  }
  // 2. 删临时账号（只删自己建的那个；服务已关或开始时就有别的 WebDAV 账号，这里都删得掉）
  try {
    if (userId) {
      const r = await deleteAccount(userId)
      const accounts = (await getAccounts()).json.accounts ?? []
      check(
        '临时账号已删除',
        r.status === 200 && !accounts.some((a) => a.id === userId),
        `${r.status} ${r.json.message ?? ''}`
      )
    }
  } catch (e) {
    check('删除临时账号', false, String(e))
  }
  // 3. 云端临时目录移入回收站，再把本脚本的残留条目按名字前缀彻底删除
  //    （目录名与条目前缀都带本次运行的时间戳，不会匹配到任何别的条目）
  try {
    if ((await listCloud(TMP_PARENT)).some((i) => i.name === TMP_NAME)) {
      await api('POST', '/api/files/delete', { path: TMP, recursive: true })
      await sleep(2000)
    }
    // 轮询回收站收齐本脚本的条目（目录本体可能晚一两秒才出现在回收站），按 id 彻底删除
    const t0 = Date.now()
    let leftover = []
    while (Date.now() - t0 < 30_000) {
      leftover = []
      let cursor = null
      for (let page = 0; page < 20; page++) {
        const q = cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''
        const r = await api('GET', `/api/recycle?limit=100${q}`)
        if (r.status !== 200) break
        for (const x of r.json?.items ?? []) {
          if (x.name === TMP_NAME || x.name.startsWith(IN)) leftover.push(x)
        }
        cursor = r.json?.next_cursor
        if (!cursor) break
      }
      if (leftover.some((x) => x.name === TMP_NAME) || Date.now() - t0 > 25_000) break
      await sleep(2000)
    }
    if (leftover.length) {
      const ids = leftover.map((x) => x.id)
      for (let i = 0; i < ids.length; i += 100) {
        await api('POST', '/api/recycle/delete', { ids: ids.slice(i, i + 100) })
      }
      await sleep(2000)
    }
    const clean = await until(async () =>
      (await listCloud(TMP_PARENT)).some((i) => i.name === TMP_NAME) ? null : true
    )
    check('云端临时目录已清除', !!clean)
    console.log(`回收站清理：彻底删除本脚本条目 ${leftover.length} 个（前缀 ${IN}* 与 ${TMP_NAME}）`)
  } catch (e) {
    console.log(`清理云端临时目录 / 回收站失败（需要人工检查 ${TMP} 与 ${IN}*）：${e.message ?? e}`)
  }
  const failed = results.filter((r) => !r).length
  console.log(
    `\n合计 ${results.length} 项，失败 ${failed} 项${skipped.length ? `，跳过 ${skipped.length} 项（${skipped.join('、')}）` : ''}`
  )
  process.exit(failed ? 1 : 0)
}
