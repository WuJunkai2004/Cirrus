// 一次性端到端：WebDAV 服务（账号模型：设置接口 / 账号接口 / 认证 / 读 / 写全套 / 只读 /
// 公网绑定 / 限速 / 端口占用）。会对真实云端产生副作用：新建一个云端临时目录并在里面读写
// 小文件，结束时把临时目录移入云盘回收站，再按「名字前缀」只彻底删除本脚本自己的条目。
// 脚本自建一个临时账号（名字带随机后缀，根目录 = 这个临时目录，可写），所有认证 / 读写
// 检查全部用它；账号看到的 / 就是临时目录，因此所有写操作天然落在临时目录里。
// 绝不修改或删除不是自己建的账号；「预期被拒绝的破坏性请求」（如 DELETE /）不在这里测，
// 那类断言只由脱网单测保证——对真实云盘发这种请求一旦没被拒绝就是事故。
// 前置：调试服务运行在 13900 且已登录。结束时把 enabled / public / port 恢复成开始时的
// 值，并删除临时账号。公网绑定那一段默认跳过（会在 0.0.0.0 上新开监听，可能触发
// Windows 防火墙的桌面提示）：设 CIRRUS_WEBDAV_PUBLIC_TEST=1 且有人在场才跑。
import { createServer } from 'node:net'
import { execSync } from 'node:child_process'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const PORT = Number(process.env.WEBDAV_PORT ?? 13980)
const BASE = `http://127.0.0.1:${PORT}`
const TS = Date.now().toString(36)
// 云端临时目录：临时账号的根目录（云盘路径）
const TMP = `/cirrus-webdav-test-${TS}`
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
const auth = (user = USER, pass = PASS) =>
  'Basic ' + Buffer.from(`${user}:${pass}`).toString('base64')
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
const propfind = async (path, depth = '1', opts = {}) =>
  dav('PROPFIND', path, { headers: { Depth: depth }, ...opts })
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
const setWebdav = (body) => api('PUT', '/api/system/webdav', body)
const postUser = (body) => api('POST', '/api/system/webdav/users', body)
const patchUser = (id, body) => api('PUT', `/api/system/webdav/users/${id}`, body)
const deleteUser = (id) => api('DELETE', `/api/system/webdav/users/${id}`)
const listeners = (port) =>
  execSync('netstat -ano -p tcp', { encoding: 'utf8' })
    .split('\n')
    .filter((l) => new RegExp(`[:.]${port}\\s`).test(l) && /LISTENING/.test(l))
    .map((l) => l.trim().split(/\s+/)[1])

// 当前设置的本地镜像（PUT 只认 enabled / public / port）；成功后才更新镜像
let cfg = { enabled: false, public: false, port: PORT }
const update = async (patch) => {
  const r = await setWebdav({ ...cfg, ...patch })
  if (r.status === 200) cfg = { ...cfg, ...patch }
  return r
}

let occupying = null
let userId = null
let init = null // 开始时的 WebDAV 设置与账号列表
try {
  // ---------- 0. 准备：记录初始状态、建临时目录与临时账号 ----------
  console.log('\n[0 准备]')
  init = (await getWebdav()).json
  if (!init || !Array.isArray(init.users)) {
    throw new Error(`GET /api/system/webdav 形态不对：${JSON.stringify(init)}`)
  }
  cfg = { enabled: !!init.enabled, public: !!init.public, port: Number(init.port) || PORT }
  check('记录初始设置与账号列表', true, `enabled=${cfg.enabled} public=${cfg.public} port=${cfg.port}，已有账号 ${init.users.length} 个`)

  const mk = await api('POST', '/api/files/mkdir', { path: TMP })
  check('云端临时目录已创建（账号根目录）', mk.status === 200, `${mk.status} ${mk.json?.message ?? mk.json?.raw ?? ''}`)
  if (mk.status !== 200) throw new Error('云端临时目录创建失败，无法继续')

  const created = await postUser({ name: USER, password: PASS, root: TMP, read_only: false })
  userId = created.json?.id ?? null
  check('临时账号创建成功', created.status === 200 && !!userId, `${created.status} ${JSON.stringify(created.json)}`)
  if (created.status !== 200 || !userId) throw new Error('临时账号创建失败，无法继续')
  check(
    '账号响应的形状：只给 password_set、不回传密码',
    ['id', 'name', 'root', 'read_only', 'password_set'].every((k) => k in created.json) &&
      created.json.password === undefined,
    JSON.stringify(created.json),
  )
  check('账号根目录已记录为临时目录', created.json.root === TMP, created.json.root)

  // ---------- A. 设置接口 ----------
  console.log('\n[A 设置接口]')
  const g0 = (await getWebdav()).json
  const keys = ['enabled', 'public', 'port', 'users', 'running', 'error', 'urls']
  check('GET 返回契约形状', keys.every((k) => k in g0), JSON.stringify({ ...g0, users: `${g0.users?.length} 个账号` }))
  check('GET 顶层不再有主账号字段', !('username' in g0) && !('read_only' in g0) && !('password_set' in g0), '')
  check(
    '账号列表的形状',
    (g0.users ?? []).every((u) => ['id', 'name', 'root', 'read_only', 'password_set'].every((k) => k in u)),
    JSON.stringify(g0.users?.[0] ?? null),
  )

  const r1 = await postUser({ name: 'a:b', password: 'x', root: '/', read_only: false })
  check('账号含冒号被拒绝', r1.status === 400, `${r1.status} ${r1.json.message ?? ''}`)
  const r3 = await setWebdav({ enabled: false, public: false, port: 70000 })
  check('端口越界被拒绝', r3.status === 400, `${r3.status} ${r3.json.message ?? ''}`)
  // 新契约只认 enabled / public / port：多出来的旧主账号字段必须被忽略
  const rExtra = await setWebdav({ enabled: false, public: false, port: cfg.port, username: 'ghost', password: 'x', read_only: true })
  check(
    'PUT 忽略旧的主账号字段',
    rExtra.status === 200 &&
      !('username' in rExtra.json) &&
      !('read_only' in rExtra.json) &&
      rExtra.json.enabled === false,
    JSON.stringify({ ...rExtra.json, users: `${rExtra.json.users?.length} 个` }),
  )
  if ((init.users ?? []).length === 0) {
    const r0 = await setWebdav({ enabled: true, public: false, port: PORT })
    check('没有账号时开启被拒绝', r0.status === 400, `${r0.status} ${r0.json.message ?? ''}`)
  } else {
    skip('没有账号时开启被拒绝', `开始时已有 ${init.users.length} 个账号，真机无法构造`)
  }

  const r4 = await update({ enabled: true })
  check('开启成功', r4.status === 200 && r4.json.running && r4.json.error === null, JSON.stringify(r4.json))
  check('地址列表含回环', r4.json.urls.some((u) => u === `${BASE}/`), r4.json.urls.join(' '))
  check('只监听回环地址', listeners(PORT).length > 0 && listeners(PORT).every((a) => a.startsWith('127.0.0.1:')), listeners(PORT).join(' '))
  check('密码没有明文落盘', !/password\s*=/.test(execSync(`type "%APPDATA%\\cirrus\\config.toml"`, { encoding: 'utf8' }).replace(/password_hash/g, '')))

  // ---------- B. 认证 ----------
  console.log('\n[B 认证]')
  const o0 = await dav('OPTIONS', '/', { user: null })
  check('OPTIONS 不需要认证', o0.status === 200, `${o0.status}`)
  check('OPTIONS 声明 DAV 1,2', /1/.test(o0.headers.get('dav') ?? '') && /2/.test(o0.headers.get('dav') ?? ''), o0.headers.get('dav'))
  // 能力探测一律由不挂云盘的兜底处理器应答（见 [C 读]）：根路径的方法集固定，
  // 与账号无关
  check('根路径 OPTIONS 声明 PROPFIND / LOCK / UNLOCK', ['PROPFIND', 'LOCK', 'UNLOCK'].every((m) => (o0.headers.get('allow') ?? '').includes(m)), o0.headers.get('allow'))
  const p0 = await propfind('/', '0', { user: null })
  check('无凭据 PROPFIND → 401', p0.status === 401 && /basic/i.test(p0.headers.get('www-authenticate') ?? ''), `${p0.status} ${p0.headers.get('www-authenticate')}`)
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
  check('根目录 PROPFIND 返回全部样本（含自身）', Array.isArray(d1) && d1.length === 5 && d1[0]?.isDir, `dav=${d1?.length} 项`)
  const items = await until(async () => {
    const l = await listCloud(TMP)
    return l.length >= 4 ? l : null
  })
  check('REST 列表同样能看到样本', (items ?? []).length === 4, `rest=${items?.length} 项`)
  const names = new Set((d1 ?? []).slice(1).map((e) => e.path.replace(/\/+$/, '').split('/').pop()))
  check('目录条目数与 REST 一致', (d1 ?? []).length === (items ?? []).length + 1, `dav=${(d1 ?? []).length - 1} rest=${(items ?? []).length}`)
  check('中文名往返无损', (items ?? []).every((i) => names.has(i.name)), (items ?? []).filter((i) => !names.has(i.name)).map((i) => i.name).join(' '))
  const sizes = new Map((d1 ?? []).filter((e) => !e.isDir).map((e) => [e.path.replace(/\/+$/, '').split('/').pop(), e.length]))
  check('文件长度与 REST 一致', (items ?? []).filter((i) => i.kind === 'file').every((i) => sizes.get(i.name) === i.size))
  const dirs = new Map((d1 ?? []).slice(1).map((e) => [e.path.replace(/\/+$/, '').split('/').pop(), e.isDir]))
  check('目录 / 文件类型正确', (items ?? []).every((i) => dirs.get(i.name) === (i.kind === 'dir')))

  const f = `/${bigName}`
  const rangeEnd = Math.min(4095, payload.length - 1)
  const g1 = await dav('GET', f, { headers: { Range: `bytes=0-${rangeEnd}` } })
  check('Range 请求 → 206', g1.status === 206 && g1.buf.length === rangeEnd + 1, `${g1.status} len=${g1.buf.length} content-range=${g1.headers.get('content-range')}`)
  const g2 = await dav('GET', f, { headers: { Range: 'bytes=1000-1099' } })
  check('分段内容与整段一致', g2.status === 206 && g2.buf.equals(g1.buf.subarray(1000, 1100)), `${g2.status} len=${g2.buf.length}`)
  const g3 = await dav('HEAD', f)
  check('HEAD 返回正确长度', g3.status === 200 && Number(g3.headers.get('content-length')) === payload.length, `${g3.status} ${g3.headers.get('content-length')}/${payload.length}`)
  const g4 = await dav('GET', `/${smallName}`)
  check('整文件下载内容一致', g4.status === 200 && g4.buf.equals(smallBody), `${g4.status} len=${g4.buf.length}/${smallBody.length}`)
  const g5 = await propfind('/不存在-的-目录/x.txt', '0')
  check('不存在的路径 → 404', g5.status === 404, `${g5.status}`)
  const g6 = await propfind(f, '0')
  check('PROPFIND 单个文件 → 207 且带 etag / 长度', g6.status === 207 && /getetag/.test(g6.text) && parseMultistatus(g6.text)[0]?.length === payload.length, `${g6.status} ${parseMultistatus(g6.text)[0]?.length}/${payload.length}`)
  // OPTIONS 不校验凭据，一律由不挂云盘的兜底处理器应答：已存在的目录、已存在的文件、
  // 不存在的路径、带不带凭据，拿到的方法集都一样——未认证的客户端探不出路径是否存在
  const allowOf = async (path, opts = {}) => (await dav('OPTIONS', path, opts)).headers.get('allow') ?? ''
  const allows = [
    await allowOf(`/${subName}`),
    await allowOf(f),
    await allowOf('/__cirrus_not_there__/'),
    await allowOf(f, { user: null }),
  ]
  check('OPTIONS 的方法集与路径是否存在、是否带凭据都无关', allows.every((a) => a === allows[0]), allows.join(' | '))
  check('非根路径的 OPTIONS 声明 MOVE / DELETE', ['MOVE', 'DELETE'].every((m) => allows[0].includes(m)), allows[0])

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
  const copyName = `${IN}copy.txt`
  const cp1 = await dav('COPY', f, { headers: { Destination: url(`/${copyName}`) } })
  check('COPY → 201/204', [201, 204].includes(cp1.status), `${cp1.status} ${cp1.text.slice(0, 120)}`)
  const cp2 = await until(async () => {
    const r = await dav('GET', `/${copyName}`)
    return r.status === 200 && r.buf.equals(payload2) ? r : null
  })
  check('COPY 的内容一致', !!cp2)
  const movedName = `${IN}moved.txt`
  const mv1 = await dav('MOVE', `/${copyName}`, { headers: { Destination: url(`/${movedName}`) } })
  check('MOVE → 201/204', [201, 204].includes(mv1.status), `${mv1.status} ${mv1.text.slice(0, 120)}`)
  const mvOk = await until(async () => (await dav('PROPFIND', `/${movedName}`, { headers: { Depth: '0' } })).status === 207)
  check('MOVE 后目标可访问', !!mvOk)
  const mvGone = await until(async () => (await dav('PROPFIND', `/${copyName}`, { headers: { Depth: '0' } })).status === 404)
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
  // 账号根目录上的 DELETE /（根目录保护）不在这里测：对真实云盘发「预期被拒绝」的破坏性
  // 请求不是验收手段，见 webdav/mod.rs 的 rejects_destructive_requests_targeting_root 等脱网单测。

  // ---------- E. 只读（经账号接口切换） ----------
  console.log('\n[E 只读]')
  const ro = await patchUser(userId, { read_only: true })
  check('账号切成只读', ro.status === 200 && ro.json.read_only === true, `${ro.status} ${JSON.stringify(ro.json)}`)
  const roSt = (await getWebdav()).json
  check(
    'GET 里的账号只读标记同步',
    (roSt.users ?? []).some((u) => u.id === userId && u.read_only === true),
    JSON.stringify((roSt.users ?? []).find((u) => u.id === userId) ?? null),
  )
  const roPut = await dav('PUT', `/${IN}ro.txt`, { body: 'x' })
  check('只读时 PUT 被拒绝', roPut.status === 405, `${roPut.status}`)
  check('只读时 MKCOL 被拒绝', (await dav('MKCOL', `/${IN}ro-dir`)).status === 405)
  check('只读时 PROPFIND 正常', (await propfind('/', '0')).status === 207)
  check('只读时 GET 正常', (await dav('GET', f)).status === 200)
  const roLeak = (await listCloud(TMP)).some((i) => i.name === `${IN}ro.txt`)
  check('只读没有在云端留下文件', !roLeak)
  const roBack = await patchUser(userId, { read_only: false })
  check('切回可写', roBack.status === 200 && roBack.json.read_only === false, `${roBack.status}`)
  if (roLeak) await dav('DELETE', `/${IN}ro.txt`)

  // ---------- F. 公网 ----------
  // 公网绑定会让 cirrus.exe 在 0.0.0.0 上多开一个监听，Windows 防火墙可能因此在桌面弹出
  // 「安全中心警报」——属于会弹系统对话框的测试：设 CIRRUS_WEBDAV_PUBLIC_TEST=1 且有人在场才跑。
  console.log('\n[F 公网]')
  const mainPort = new URL(API).port
  if (process.env.CIRRUS_WEBDAV_PUBLIC_TEST === '1') {
    const mainBefore = listeners(mainPort).join(' ')
    const pub = await update({ public: true })
    const lan = pub.json.urls?.filter((u) => !u.includes('127.0.0.1')) ?? []
    check('公网模式在运行', pub.status === 200 && pub.json.running, JSON.stringify(pub.json))
    check('监听 0.0.0.0', listeners(PORT).includes(`0.0.0.0:${PORT}`), listeners(PORT).join(' '))
    check('地址列表含局域网地址', lan.length > 0, lan.join(' '))
    if (lan[0]) {
      const res = await fetch(`${lan[0]}/`, {
        method: 'PROPFIND',
        headers: { Authorization: auth(), Depth: '0' },
        signal: AbortSignal.timeout(15_000),
      })
      check('经局域网地址可访问', res.status === 207, `${res.status}`)
    }
    // 主服务自己可能开着远程访问（监听 0.0.0.0），所以只断言 WebDAV 的公网开关没动它
    check('WebDAV 的公网开关不影响主服务的监听', listeners(mainPort).join(' ') === mainBefore, `${mainBefore} → ${listeners(mainPort).join(' ')}`)
    await update({ public: false })
    check('切回本机后只监听回环', listeners(PORT).every((a) => a.startsWith('127.0.0.1:')), listeners(PORT).join(' '))
  } else {
    skip('公网绑定（0.0.0.0 监听 / 局域网地址可访问 / 切回回环 / 不影响主服务监听）', '未设 CIRRUS_WEBDAV_PUBLIC_TEST=1')
  }
  const ui = await fetch(`${BASE}/`, { headers: { Authorization: auth() } })
  const uiText = await ui.text()
  check('WebDAV 端口上没有网页界面', !/<div id="app">/.test(uiText), `${ui.status} ${uiText.slice(0, 60).replace(/\s+/g, ' ')}`)
  const probeApi = await fetch(`${BASE}/api/system/info`, { headers: { Authorization: auth() } })
  check('WebDAV 端口上没有 REST API', probeApi.status !== 200 || !(await probeApi.text()).includes('Cirrus'), `${probeApi.status}`)
  const localUpload = await fetch(`${BASE}/api/upload/local`, {
    method: 'POST',
    headers: { Authorization: auth(), 'Content-Type': 'application/json' },
    body: JSON.stringify({ local_path: 'C:/Windows/win.ini', remote_dir: '/' }),
  })
  check('WebDAV 端口上没有本地文件上传接口', localUpload.status !== 200, `${localUpload.status} ${(await localUpload.text()).slice(0, 60)}`)

  // ---------- G. 限速 ----------
  console.log('\n[G 限速]')
  let lastStatus = 0
  for (let i = 0; i < 12; i++) lastStatus = (await propfind('/', '0', { pass: `wrong-${i}` })).status
  const blocked = await propfind('/', '0')
  check('连续失败后被限流', blocked.status === 429, `最后一次错密码=${lastStatus} 之后正确密码=${blocked.status}`)
  // 重启监听清限流状态：关掉再开启（账号不变）
  const gOff = await update({ enabled: false })
  const gOffOk = gOff.status === 200 && listeners(PORT).length === 0
  await update({ enabled: true })
  check('重启服务后限流状态清零', gOffOk && (await propfind('/', '0')).status === 207, `off=${gOff.status}`)

  // ---------- H. 端口占用 ----------
  console.log('\n[H 端口占用]')
  occupying = createServer()
  await new Promise((r) => occupying.listen(PORT + 1, '127.0.0.1', r))
  const busy = await update({ port: PORT + 1 })
  check('端口被占用时启动失败并给出原因', busy.status === 200 && !busy.json.running && /\d+/.test(busy.json.error ?? ''), JSON.stringify(busy.json))
  check('失败后原端口不再监听', listeners(PORT).length === 0, listeners(PORT).join(' '))
  await new Promise((r) => occupying.close(r))
  occupying = null
  const back = await update({ port: PORT })
  check('改回可用端口后恢复运行', back.status === 200 && back.json.running && back.json.error === null, JSON.stringify(back.json))
} catch (e) {
  check('脚本执行中断', false, e instanceof Error ? e.stack ?? e.message : String(e))
} finally {
  occupying?.close()
  // 收尾（每步尽力而为、互不影响）：恢复设置 → 删临时账号 → 清云端临时目录与回收站残留
  console.log('\n[收尾]')
  // 1. 设置恢复成开始时的值（临时账号此时还在，即使恢复成开启也能过「至少一个账号」校验）
  try {
    const want = { enabled: !!init?.enabled, public: !!init?.public, port: Number(init?.port) || PORT }
    const r = await setWebdav(want)
    const now = (await getWebdav()).json
    check(
      '设置已恢复',
      r.status === 200 && now.enabled === want.enabled && now.public === want.public && now.port === want.port,
      `${r.status} enabled=${now.enabled} public=${now.public} port=${now.port}`,
    )
    if (!want.enabled) check('恢复后停止监听', listeners(PORT).length === 0, listeners(PORT).join(' '))
  } catch (e) {
    check('恢复设置', false, String(e))
  }
  // 2. 删临时账号（只删自己建的那个；服务已关或开始时就有别的账号，这里都删得掉）
  try {
    if (userId) {
      const r = await deleteUser(userId)
      const users = (await getWebdav()).json.users ?? []
      check(
        '临时账号已删除',
        r.status === 200 && !users.some((u) => u.id === userId),
        `${r.status} ${r.json.message ?? ''}`,
      )
    }
  } catch (e) {
    check('删除临时账号', false, String(e))
  }
  // 3. 云端临时目录移入回收站，再把本脚本的残留条目按名字前缀彻底删除
  //    （目录名与条目前缀都带本次运行的时间戳，不会匹配到任何别的条目）
  try {
    if ((await listCloud('/')).some((i) => i.name === TMP.slice(1))) {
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
          if (x.name === TMP.slice(1) || x.name.startsWith(IN)) leftover.push(x)
        }
        cursor = r.json?.next_cursor
        if (!cursor) break
      }
      if (leftover.some((x) => x.name === TMP.slice(1)) || Date.now() - t0 > 25_000) break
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
      (await listCloud('/')).some((i) => i.name === TMP.slice(1)) ? null : true,
    )
    check('云端临时目录已清除', !!clean)
    console.log(`回收站清理：彻底删除本脚本条目 ${leftover.length} 个（前缀 ${IN}* 与 ${TMP.slice(1)}）`)
  } catch (e) {
    console.log(`清理云端临时目录 / 回收站失败（需要人工检查 ${TMP} 与 ${IN}*）：${e.message ?? e}`)
  }
  const failed = results.filter((r) => !r).length
  console.log(`\n合计 ${results.length} 项，失败 ${failed} 项${skipped.length ? `，跳过 ${skipped.length} 项（${skipped.join('、')}）` : ''}`)
  process.exit(failed ? 1 : 0)
}
