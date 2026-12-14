// 一次性端到端：WebDAV 服务（设置接口 / 认证 / 读 / 写全套 / 只读 / 公网绑定 / 限速 / 端口占用）
// 会对真实云端产生副作用：新建临时目录、上传小文件，结束时删除临时目录（移入云盘回收站）。
// 写操作只发生在脚本自建的临时目录里；「预期被拒绝的破坏性请求」（如 DELETE /）不在这里测，
// 那类断言只由脱网单测保证——对真实云盘发这种请求一旦没被拒绝就是事故。
// 前置：调试服务运行在 13900 且已登录。结束时把 WebDAV 关掉（账号会留在 config.toml 里）。
import { createServer } from 'node:net'
import { execSync } from 'node:child_process'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const PORT = Number(process.env.WEBDAV_PORT ?? 13980)
const BASE = `http://127.0.0.1:${PORT}`
const USER = 'diag'
const PASS = `diag-${Date.now().toString(36)}`
const TS = Date.now().toString(36)
const TMP = `/cirrus-webdav-test-${TS}`
// 只读取这个目录；所有写操作都只落在 TMP 里
const dir = '/手机图片'
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const results = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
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
const rest = async (path) => {
  const res = await fetch(`${API}${path}`, { signal: AbortSignal.timeout(30_000) })
  return res.json()
}
const setWebdav = async (body) => {
  const res = await fetch(`${API}/api/system/webdav`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(30_000),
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
const listeners = (port) =>
  execSync('netstat -ano -p tcp', { encoding: 'utf8' })
    .split('\n')
    .filter((l) => new RegExp(`[:.]${port}\\s`).test(l) && /LISTENING/.test(l))
    .map((l) => l.trim().split(/\s+/)[1])

// 上一次 PUT 的完整设置，之后每次只改一个字段
let cfg = { enabled: false, public: false, read_only: false, port: PORT, username: USER, password: PASS }
const update = async (patch) => {
  const { password, ...rest } = cfg
  const r = await setWebdav({ ...rest, ...(cfg.password_set ? {} : { password }), ...patch })
  if (r.status === 200) cfg = { ...cfg, ...patch, password_set: r.json.password_set }
  return r
}

let occupying = null
try {
  // ---------- A. 设置接口 ----------
  console.log('\n[A 设置接口]')
  const g0 = await (await fetch(`${API}/api/system/webdav`)).json()
  const keys = ['enabled', 'public', 'read_only', 'port', 'username', 'password_set', 'running', 'error', 'urls']
  check('GET 返回契约形状', keys.every((k) => k in g0), JSON.stringify(g0))

  const r1 = await setWebdav({ enabled: true, public: false, read_only: false, port: PORT, username: '' })
  check('没有账号时开启被拒绝', r1.status === 400, `${r1.status} ${r1.json.message ?? ''}`)
  const r2 = await setWebdav({ enabled: true, public: false, read_only: false, port: PORT, username: 'a:b', password: PASS })
  check('账号含冒号被拒绝', r2.status === 400, `${r2.status} ${r2.json.message ?? ''}`)
  const r3 = await setWebdav({ enabled: true, public: false, read_only: false, port: 70000, username: USER, password: PASS })
  check('端口越界被拒绝', r3.status === 400, `${r3.status} ${r3.json.message ?? ''}`)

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
  const p0 = await propfind('/', '0', { user: null })
  check('无凭据 PROPFIND → 401', p0.status === 401 && /basic/i.test(p0.headers.get('www-authenticate') ?? ''), `${p0.status} ${p0.headers.get('www-authenticate')}`)
  const p1 = await propfind('/', '0', { pass: 'wrong' })
  check('错密码 → 401', p1.status === 401, `${p1.status}`)
  const p2 = await propfind('/', '0', { user: 'nobody' })
  check('错账号 → 401', p2.status === 401, `${p2.status}`)
  const p3 = await propfind('/', '0')
  check('正确凭据 → 207', p3.status === 207, `${p3.status}`)
  const o1 = await dav('OPTIONS', dir, { user: null })
  check('目录上 OPTIONS 声明 DELETE / MOVE / PROPFIND', ['DELETE', 'MOVE', 'PROPFIND'].every((m) => (o1.headers.get('allow') ?? '').includes(m)), o1.headers.get('allow'))
  // dav-server 只对「不存在的路径」列 MKCOL / PUT（客户端建目录前的探测）
  const o3 = await dav('OPTIONS', '/__cirrus_not_there__/', { user: null })
  check('不存在的路径上 OPTIONS 声明 MKCOL / PUT', ['MKCOL', 'PUT'].every((m) => (o3.headers.get('allow') ?? '').includes(m)), o3.headers.get('allow'))

  // ---------- C. 读 ----------
  console.log('\n[C 读]')
  const root = parseMultistatus((await propfind('/', '1')).text)
  check('根目录 PROPFIND 返回条目', root.length > 1 && root[0]?.isDir, `${root.length} 项`)
  const listing = await rest(`/api/files/list?path=${encodeURIComponent(dir)}&page=1&page_size=500`)
  const items = listing.items ?? []
  const d1 = parseMultistatus((await propfind(dir, '1')).text)
  check('目录条目数与 REST 一致', d1.length === items.length + 1, `dav=${d1.length - 1} rest=${items.length}`)
  const names = new Set(d1.slice(1).map((e) => e.path.replace(/\/+$/, '').split('/').pop()))
  check('中文名往返无损', items.every((i) => names.has(i.name)), [...items].filter((i) => !names.has(i.name)).map((i) => i.name).join(' '))
  const sizes = new Map(d1.filter((e) => !e.isDir).map((e) => [e.path.replace(/\/+$/, '').split('/').pop(), e.length]))
  check('文件长度与 REST 一致', items.filter((i) => i.kind === 'file').every((i) => sizes.get(i.name) === i.size))
  const dirs = new Map(d1.slice(1).map((e) => [e.path.replace(/\/+$/, '').split('/').pop(), e.isDir]))
  check('目录 / 文件类型正确', items.every((i) => dirs.get(i.name) === (i.kind === 'dir')))

  const files = items.filter((i) => i.kind === 'file').sort((a, b) => a.size - b.size)
  const big = files.find((f) => f.size >= 4096) ?? files.at(-1)
  const small = files[0]
  if (!big) throw new Error('目录里没有文件，无法测下载')
  const f = `${dir}/${big.name}`
  const rangeEnd = Math.min(4095, big.size - 1)
  const g1 = await dav('GET', f, { headers: { Range: `bytes=0-${rangeEnd}` } })
  check('Range 请求 → 206', g1.status === 206 && g1.buf.length === rangeEnd + 1, `${g1.status} len=${g1.buf.length} content-range=${g1.headers.get('content-range')}`)
  const g2 = await dav('GET', f, { headers: { Range: 'bytes=1000-1099' } })
  check('分段内容与整段一致', g2.status === 206 && g2.buf.equals(g1.buf.subarray(1000, 1100)), `${g2.status} len=${g2.buf.length}`)
  const g3 = await dav('HEAD', f)
  check('HEAD 返回正确长度', g3.status === 200 && Number(g3.headers.get('content-length')) === big.size, `${g3.status} ${g3.headers.get('content-length')}/${big.size}`)
  const g4 = await dav('GET', `${dir}/${small.name}`)
  check('整文件下载长度正确', g4.status === 200 && g4.buf.length === small.size, `${g4.status} len=${g4.buf.length}/${small.size}`)
  const g5 = await propfind('/不存在-的-目录/x.txt', '0')
  check('不存在的路径 → 404', g5.status === 404, `${g5.status}`)
  const g6 = await propfind(`${dir}/${big.name}`, '0')
  check('PROPFIND 单个文件 → 207 且带 etag / 长度', g6.status === 207 && /getetag/.test(g6.text) && parseMultistatus(g6.text)[0]?.length === big.size, `${g6.status} ${parseMultistatus(g6.text)[0]?.length}/${big.size}`)
  const o2 = await dav('OPTIONS', f, { user: null })
  check('文件上 OPTIONS 声明 GET / HEAD / PUT', ['GET', 'HEAD', 'PUT'].every((m) => (o2.headers.get('allow') ?? '').includes(m)), o2.headers.get('allow'))

  // ---------- D. 写 ----------
  console.log('\n[D 写]')
  const payload = Buffer.from(`cirrus webdav diag ${TS}\n`.repeat(200))
  const payload2 = Buffer.from(`覆盖后的内容 ${TS}\n`.repeat(100))
  const mk1 = await dav('MKCOL', TMP)
  check('MKCOL → 201', mk1.status === 201, `${mk1.status} ${mk1.text.slice(0, 120)}`)
  check('MKCOL 重复 → 405', (await dav('MKCOL', TMP)).status === 405)
  const rootHas = await until(async () => {
    const l = await rest(`/api/files/list?path=${encodeURIComponent('/')}&page=1&page_size=500`)
    return l.items?.some((i) => i.name === TMP.slice(1)) ? l : null
  })
  check('网页端列表能看到 WebDAV 新建的目录', !!rootHas)
  const put1 = await dav('PUT', `${TMP}/hello.txt`, { body: payload })
  check('PUT 新文件成功', [201, 204].includes(put1.status), `${put1.status} ${put1.text.slice(0, 120)}`)
  const pf1 = parseMultistatus((await propfind(`${TMP}/hello.txt`, '0')).text)
  check('上传后的长度正确', pf1[0]?.length === payload.length, `${pf1[0]?.length}/${payload.length}`)
  const get1 = await dav('GET', `${TMP}/hello.txt`)
  check('上传的内容读回一致', get1.status === 200 && get1.buf.equals(payload), `${get1.status} len=${get1.buf.length}`)
  const put2 = await dav('PUT', `${TMP}/hello.txt`, { body: payload2 })
  check('PUT 覆盖已有文件成功', [201, 204].includes(put2.status), `${put2.status} ${put2.text.slice(0, 160)}`)
  const get2 = await until(async () => {
    const r = await dav('GET', `${TMP}/hello.txt`)
    return r.status === 200 && r.buf.equals(payload2) ? r : null
  })
  check('覆盖后读回新内容', !!get2, get2 ? '' : `len=${(await dav('GET', `${TMP}/hello.txt`)).buf.length}`)
  const dup = parseMultistatus((await propfind(TMP, '1')).text).filter((e) => e.path.includes('hello.txt'))
  check('覆盖没有产生副本', dup.length === 1, `${dup.length} 个 hello.txt`)
  const cp1 = await dav('COPY', `${TMP}/hello.txt`, { headers: { Destination: url(`${TMP}/copy.txt`) } })
  check('COPY → 201/204', [201, 204].includes(cp1.status), `${cp1.status} ${cp1.text.slice(0, 120)}`)
  const cp2 = await until(async () => {
    const r = await dav('GET', `${TMP}/copy.txt`)
    return r.status === 200 && r.buf.equals(payload2) ? r : null
  })
  check('COPY 的内容一致', !!cp2)
  const mv1 = await dav('MOVE', `${TMP}/copy.txt`, { headers: { Destination: url(`${TMP}/moved.txt`) } })
  check('MOVE → 201/204', [201, 204].includes(mv1.status), `${mv1.status} ${mv1.text.slice(0, 120)}`)
  const mvOk = await until(async () => (await dav('PROPFIND', `${TMP}/moved.txt`, { headers: { Depth: '0' } })).status === 207)
  check('MOVE 后目标可访问', !!mvOk)
  const mvGone = await until(async () => (await dav('PROPFIND', `${TMP}/copy.txt`, { headers: { Depth: '0' } })).status === 404)
  check('MOVE 后源已不存在', !!mvGone)
  check('MKCOL 子目录 → 201', (await dav('MKCOL', `${TMP}/sub`)).status === 201)
  const mv2 = await dav('MOVE', `${TMP}/moved.txt`, { headers: { Destination: url(`${TMP}/sub/inside.txt`) } })
  check('跨目录 MOVE → 201/204', [201, 204].includes(mv2.status), `${mv2.status} ${mv2.text.slice(0, 120)}`)
  const ro1 = await propfind(`${TMP}/sub/inside.txt`, '0')
  check('跨目录 MOVE 后目标存在', ro1.status === 207, ro1.status)
  const del1 = await dav('DELETE', `${TMP}/hello.txt`)
  check('DELETE 文件 → 204', del1.status === 204, `${del1.status}`)
  check('DELETE 后 → 404', (await propfind(`${TMP}/hello.txt`, '0')).status === 404)
  // 「删目录是一次整体调用」不在这里断言：它靠读服务端日志，而日志在这个运行方式下有缓冲。
  // 这条性质由脱网单测锁定（webdav/mod.rs 的 delete_on_collection_is_a_single_remove_dir）。
  const del2 = await dav('DELETE', TMP)
  check('DELETE 目录 → 204', del2.status === 204, `${del2.status}`)
  const gone = await until(async () => (await propfind(TMP, '0')).status === 404)
  check('目录删除后 → 404', !!gone)
  const rootClean = await until(async () => {
    const l = await rest(`/api/files/list?path=${encodeURIComponent('/')}&page=1&page_size=500`)
    return l.items?.some((i) => i.name === TMP.slice(1)) ? null : l
  })
  check('云端临时目录已清除', !!rootClean)
  // 根目录保护（DELETE / 等）不在这里测：对真实云盘发「预期被拒绝」的破坏性请求不是验收手段，
  // 见 webdav/mod.rs 的 rejects_destructive_requests_targeting_root 等脱网单测。

  // ---------- E. 只读 ----------
  console.log('\n[E 只读]')
  const ro = await update({ read_only: true })
  check('切到只读后仍在运行', ro.status === 200 && ro.json.running && ro.json.read_only, JSON.stringify(ro.json))
  const roPut = await dav('PUT', `/cirrus-ro-${TS}.txt`, { body: 'x' })
  check('只读时 PUT 被拒绝', roPut.status === 405, `${roPut.status}`)
  check('只读时 MKCOL 被拒绝', (await dav('MKCOL', `/cirrus-ro-${TS}`)).status === 405)
  check('只读时 PROPFIND 正常', (await propfind('/', '0')).status === 207)
  check('只读时 GET 正常', (await dav('GET', `${dir}/${small.name}`)).status === 200)
  const roLeak = (await rest(`/api/files/list?path=${encodeURIComponent('/')}&page=1&page_size=500`)).items.some((i) => i.name === `cirrus-ro-${TS}.txt`)
  check('只读没有在云端留下文件', !roLeak)
  await update({ read_only: false })
  if (roLeak) await dav('DELETE', `/cirrus-ro-${TS}.txt`)

  // ---------- F. 公网 ----------
  console.log('\n[F 公网]')
  const pub = await update({ public: true })
  const lan = pub.json.urls?.filter((u) => !u.includes('127.0.0.1')) ?? []
  check('公网模式在运行', pub.status === 200 && pub.json.running, JSON.stringify(pub.json))
  check('监听 0.0.0.0', listeners(PORT).includes(`0.0.0.0:${PORT}`), listeners(PORT).join(' '))
  check('地址列表含局域网地址', lan.length > 0, lan.join(' '))
  if (lan[0]) {
    const res = await fetch(lan[0] + encodeURIComponent(dir).replace(/%2F/g, '/') + '/', {
      method: 'PROPFIND',
      headers: { Authorization: auth(), Depth: '0' },
      signal: AbortSignal.timeout(15_000),
    })
    check('经局域网地址可访问', res.status === 207, `${res.status}`)
  }
  const main = listeners(new URL(API).port)
  check('主服务仍只监听回环地址', main.length > 0 && main.every((a) => a.startsWith('127.0.0.1:')), main.join(' '))
  const ui = await fetch(`${BASE}/`, { headers: { Authorization: auth() } })
  const uiText = await ui.text()
  check('WebDAV 端口上没有网页界面', !/<div id="app">/.test(uiText), `${ui.status} ${uiText.slice(0, 60).replace(/\s+/g, ' ')}`)
  const api = await fetch(`${BASE}/api/system/info`, { headers: { Authorization: auth() } })
  check('WebDAV 端口上没有 REST API', api.status !== 200 || !(await api.text()).includes('Cirrus'), `${api.status}`)
  const localUpload = await fetch(`${BASE}/api/upload/local`, {
    method: 'POST',
    headers: { Authorization: auth(), 'Content-Type': 'application/json' },
    body: JSON.stringify({ local_path: 'C:/Windows/win.ini', remote_dir: '/' }),
  })
  check('WebDAV 端口上没有本地文件上传接口', localUpload.status !== 200, `${localUpload.status} ${(await localUpload.text()).slice(0, 60)}`)
  await update({ public: false })
  check('切回本机后只监听回环', listeners(PORT).every((a) => a.startsWith('127.0.0.1:')), listeners(PORT).join(' '))

  // ---------- G. 限速 ----------
  console.log('\n[G 限速]')
  let lastStatus = 0
  for (let i = 0; i < 12; i++) lastStatus = (await propfind('/', '0', { pass: `wrong-${i}` })).status
  const blocked = await propfind('/', '0')
  check('连续失败后被限流', blocked.status === 429, `最后一次错密码=${lastStatus} 之后正确密码=${blocked.status}`)
  await update({ read_only: true })
  check('重启服务后限流状态清零', (await propfind('/', '0')).status === 207)
  await update({ read_only: false })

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
  // 关掉 WebDAV，恢复到测试前的开启状态
  try {
    const off = await update({ enabled: false })
    check('关闭后停止监听', off.status === 200 && !off.json.running && listeners(PORT).length === 0, JSON.stringify(off.json))
  } catch (e) {
    check('关闭 WebDAV', false, String(e))
  }
  const failed = results.filter((r) => !r).length
  console.log(`\n合计 ${results.length} 项，失败 ${failed} 项`)
  process.exit(failed ? 1 : 0)
}
