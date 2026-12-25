#!/usr/bin/env node
/**
 * mock 对契约的全面体检。mock 平时会按契约自校验自己的响应（见 mock-server.mjs 文件头），但冒烟只
 * 请求得到约一半的契约路由、SSE 事件也只校验到收尾那一条。这里自己起三个临时 mock（普通实例 / 只有
 * 访问与上传权限的账号 / 带删除权限的账号），对契约里每条有响应类型的路由各发请求、把 SSE 事件全采下来，
 * 用 Ajv 按 contract.schema.json 校验：2xx 用该路由的响应类型，错误响应用统一的错误体，事件用
 * GET /api/events 的类型。
 *
 * 另有两项 schema 表达不了的行为断言：普通实例的 SSE 连接必须收到事件（出过：连接一建就被移出广播
 * 名单，冒烟却一直全绿——回归节用的是 EventSource 替身）；账号实例不得收到本机任务的演示事件
 * （后端按发起账号隔离事件流）。
 *
 * 怎么跑：`npm run mock:probe`（改 mock-server.mjs、改接口契约、或 gen:api 之后必跑，约 20 秒）。
 * 有不符非零退出。默认只打印不符项与汇总，`--verbose` 打印每个请求。端口从 13931 起连占三个，
 * 被占就 `CIRRUS_PROBE_PORT=<起始端口>` 换一段。
 *
 * 依赖 mock 的样本：根目录下至少有一个文件和一个目录、账号实例的根（默认 `/相册`）下至少有一个文件、
 * 回收站至少一条。改 mock 的样本数据时这里要跟着对一眼。
 *
 * 怎么加请求：往下面的请求计划里加一条 `probe(端口, 方法, 路径, 请求体)`；需要用前一个响应里的值
 * （任务 id、计划 id）就像现有的那样接住返回值。想在别的会话形态下测，就加一个实例并照账号实例那段写。
 */
import { spawn } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { get } from 'node:http'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import Ajv2020 from 'ajv/dist/2020.js'

const here = path.dirname(fileURLToPath(import.meta.url))
const MOCK = path.join(here, 'mock-server.mjs')
const VERBOSE = process.argv.includes('--verbose')
const BASE_PORT = Number(process.env.CIRRUS_PROBE_PORT) || 13931
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

// ---------- 契约 ----------
// schema 是 draft 2020-12（从 ajv/dist/2020.js 引入）。Ajv 默认的 strict 模式连 x- 前缀的自定义关键字也拒绝，
// strictSchema: false 只放宽「未知关键字」这一项
const schema = JSON.parse(readFileSync(path.join(here, '../src/api/contract.schema.json'), 'utf8'))
const ajv = new Ajv2020({ allErrors: true, strictSchema: false })
ajv.addSchema(schema, 'cirrus-contract')
const validatorOf = (type) => ajv.getSchema(`cirrus-contract#/$defs/${type}`)
const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
// 契约路由的 path 用 axum 的写法：{id} 匹配一段不含 / 的字符
const matchers = schema['x-cirrus-routes']
  .filter((r) => r.dir === 'res')
  .map((r) => ({ ...r, re: new RegExp('^' + escapeRe(r.path).replace(/\\\{[^}]+\\\}/g, '[^/]+') + '/?$') }))
const errorValidator = validatorOf(schema['x-cirrus-error'])
const eventRoute = matchers.find((m) => m.method === 'GET' && m.path === '/api/events')
const eventValidator = validatorOf(eventRoute.type)

// ---------- 起三个临时 mock ----------
const INSTANCES = [
  { port: BASE_PORT, env: {}, label: '普通实例' },
  {
    port: BASE_PORT + 1,
    env: { CIRRUS_MOCK_SESSION: 'account', CIRRUS_MOCK_SESSION_PERMS: 'read,write' },
    label: '账号（访问 + 上传）',
  },
  {
    port: BASE_PORT + 2,
    env: { CIRRUS_MOCK_SESSION: 'account', CIRRUS_MOCK_SESSION_PERMS: 'read,write,overwrite,delete' },
    label: '账号（带删除）',
  },
]
const [PLAIN, ACCOUNT, ACCOUNT_DEL] = INSTANCES.map((i) => i.port)
const procs = []
const bootOutput = []
let stopping = false
for (const i of INSTANCES) {
  const child = spawn(process.execPath, [MOCK], {
    env: { ...process.env, CIRRUS_MOCK_PORT: String(i.port), ...i.env },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  child.stdout.on('data', (d) => bootOutput.push(`:${i.port} ${String(d).trim()}`))
  child.stderr.on('data', (d) => bootOutput.push(`:${i.port} ${String(d).trim()}`))
  child.on('exit', (code, signal) => {
    if (!stopping) bootOutput.push(`:${i.port} 进程退出 code=${code} signal=${signal}`)
  })
  procs.push(child)
}
const stopAll = () => {
  stopping = true
  for (const p of procs) p.kill()
}

let ready = true
for (const i of INSTANCES) {
  let up = false
  for (let k = 0; k < 100 && !up; k++) {
    try {
      const r = await fetch(`http://127.0.0.1:${i.port}/api/auth/status`)
      await r.text()
      up = r.ok
    } catch {
      /* 还没起来 */
    }
    if (!up) await sleep(200)
  }
  if (!up) {
    ready = false
    console.error(`!! ${i.label}（:${i.port}）在 20 秒内没就绪`)
  }
}
if (!ready) {
  console.error('mock 子进程的输出：\n' + (bootOutput.join('\n') || '（没有任何输出）'))
  stopAll()
  process.exit(4)
}

// ---------- SSE 采集：三个实例各连一条（用 node:http，贴近浏览器自己建连接的情形）----------
const events = Object.fromEntries(INSTANCES.map((i) => [i.port, []]))
const sseReqs = {}
for (const i of INSTANCES) {
  const req = get(`http://127.0.0.1:${i.port}/api/events`, (res) => {
    res.setEncoding('utf8')
    let buf = ''
    res.on('data', (chunk) => {
      buf += chunk
      let j
      while ((j = buf.indexOf('\n\n')) >= 0) {
        for (const line of buf.slice(0, j).split('\n'))
          if (line.startsWith('data: ')) events[i.port].push(line.slice(6))
        buf = buf.slice(j + 2)
      }
    })
  })
  req.on('error', (e) => bootOutput.push(`:${i.port} SSE 连接异常 ${e.message}`))
  sseReqs[i.port] = req
  await sleep(600)
}

// ---------- 发请求并校验 ----------
async function call(port, method, pathname, body) {
  const init = { method, headers: {} }
  if (body instanceof FormData) init.body = body
  else if (body !== undefined) {
    init.headers['content-type'] = 'application/json'
    init.body = JSON.stringify(body)
  }
  const r = await fetch(`http://127.0.0.1:${port}${pathname}`, init)
  const text = await r.text()
  let json = null
  try {
    json = JSON.parse(text)
  } catch {
    /* 非 JSON：流式 / 二进制接口不在契约里，这里的请求计划不碰它们 */
  }
  return { status: r.status, json, text }
}

const rows = []
async function probe(port, method, pathname, body) {
  const res = await call(port, method, pathname, body)
  const bare = pathname.split('?')[0]
  const matched = matchers.find((m) => m.method === method && m.re.test(bare))
  // route = 命中的契约路由（「方法 路径模板」），用来算哪些契约路由没被请求到
  const row = {
    port,
    method,
    path: bare,
    status: res.status,
    ok: false,
    type: '',
    errors: [],
    route: matched ? `${matched.method} ${matched.path}` : '',
  }
  if (!res.json) {
    row.type = '非 JSON'
    row.errors = ['响应不是 JSON（契约里这条路由的响应应当是 JSON）']
  } else if (!matched) {
    row.type = '契约里没有这条路由'
    row.errors = ['mock 回了 JSON，但契约里查不到这条路由——要么 mock 多了接口，要么契约漏登记']
  } else {
    const isErr = res.status >= 400
    row.type = isErr ? `${matched.type}（按错误体）` : matched.type
    const validate = isErr ? errorValidator : validatorOf(matched.type)
    row.ok = validate(res.json)
    row.errors = row.ok ? [] : (validate.errors ?? []).map((e) => `${e.instancePath || '/'} ${e.message}`)
  }
  rows.push(row)
  return res
}
const q = encodeURIComponent
const multipart = (dir, name) => {
  const fd = new FormData()
  fd.append('path', dir)
  fd.append('file', new Blob(['probe']), name)
  return fd
}

// 普通实例：对契约里每条有响应类型的路由至少发一次（流式 / 二进制的 preview、thumb、downloads/{id} 不在契约里，不碰）
await probe(PLAIN, 'GET', '/api/auth/status')
await probe(PLAIN, 'POST', '/api/auth/login', { token: 'probe-token-0123456789' })
await probe(PLAIN, 'POST', '/api/auth/logout')
const root = await probe(PLAIN, 'GET', '/api/files/list?path=/')
const aFile = (root.json?.items ?? []).find((i) => i.kind === 'file')
const aDir = (root.json?.items ?? []).find((i) => i.kind === 'dir')
const fp = aFile ? `/${aFile.name}` : '/'
const dp = aDir ? `/${aDir.name}` : '/'
await probe(PLAIN, 'GET', `/api/files/list?path=${q(dp)}&page=1&page_size=50`)
await probe(PLAIN, 'POST', '/api/files/mkdir', { path: '/__probe' })
await probe(PLAIN, 'POST', '/api/files/rename', { source: '/__probe', target_name: '__probe2' })
await probe(PLAIN, 'POST', '/api/files/move', { sources: ['/__probe2'], target_dir: dp })
await probe(PLAIN, 'POST', '/api/files/copy', { sources: [`${dp}/__probe2`], target_dir: '/' })
await probe(PLAIN, 'POST', '/api/files/copy', { sources: [fp], target_dir: dp })
await probe(PLAIN, 'POST', '/api/files/delete', { path: '/__probe2', recursive: true })
await probe(PLAIN, 'POST', '/api/files/delete', { path: `${dp}/__probe2`, recursive: true })
await probe(PLAIN, 'GET', `/api/files/download?path=${q(fp)}`)
await probe(PLAIN, 'GET', '/api/gallery?path=/')
const recycle = await probe(PLAIN, 'GET', '/api/recycle?limit=5')
const rid = recycle.json?.items?.[0]?.id
await probe(PLAIN, 'POST', '/api/recycle/restore', { ids: [rid] })
await probe(PLAIN, 'POST', '/api/recycle/delete', { ids: [rid] })
const endpoint = { type: 'cloud', path: dp }
const plan = await probe(PLAIN, 'POST', '/api/sync/plan', {
  source: endpoint,
  dest: { type: 'local', path: 'C:/probe' },
  options: { delete: true },
})
await probe(PLAIN, 'POST', '/api/sync/execute', { plan_id: plan.json?.plan_id })
await probe(PLAIN, 'POST', '/api/sync/execute', { plan_id: 'no-such-plan' })
await probe(PLAIN, 'GET', '/api/sync/tasks')
const def = { name: 'probe', direction: 'download', local_dir: 'C:/probe', cloud_dir: dp }
const made = await probe(PLAIN, 'POST', '/api/sync/tasks', def)
const tid = made.json?.task?.id
await probe(PLAIN, 'POST', '/api/sync/tasks/update', { id: tid, ...def, direction: 'upload' })
const preview = await probe(PLAIN, 'POST', '/api/sync/tasks/preview', { id: tid })
await probe(PLAIN, 'POST', '/api/sync/tasks/run', { id: tid })
await probe(PLAIN, 'POST', '/api/sync/tasks/execute', { id: tid, plan_id: preview.json?.plan_id })
await probe(PLAIN, 'GET', `/api/sync/tasks/${tid}/runs?limit=10`)
await probe(PLAIN, 'POST', '/api/sync/tasks/delete', { id: tid })
await probe(PLAIN, 'GET', '/api/system/info')
await probe(PLAIN, 'POST', '/api/system/clear-cache')
await probe(PLAIN, 'POST', '/api/system/open')
await probe(PLAIN, 'POST', '/api/system/quit')
await probe(PLAIN, 'GET', '/api/system/remote')
await probe(PLAIN, 'POST', '/api/system/remote', { enabled: false, allowed_ips: [], allowed_hosts: [] })
await probe(PLAIN, 'GET', '/api/system/settings')
await probe(PLAIN, 'POST', '/api/system/settings', { auto_open: false, autostart: false })
await probe(PLAIN, 'GET', '/api/system/webdav')
await probe(PLAIN, 'POST', '/api/system/webdav', { enabled: false })
await probe(PLAIN, 'GET', '/api/system/accounts')
await probe(PLAIN, 'POST', '/api/system/accounts', {
  name: 'probe',
  password: 'pw',
  root: '/',
  permissions: ['read', 'write'],
})
const accounts = await call(PLAIN, 'GET', '/api/system/accounts')
const accId = accounts.json?.accounts?.[0]?.id
await probe(PLAIN, 'POST', '/api/system/accounts/update', { id: accId, name: 'probe2' })
await probe(PLAIN, 'POST', '/api/system/accounts/delete', { id: accId })
await probe(PLAIN, 'GET', '/api/transfers')
const download = await probe(PLAIN, 'POST', '/api/downloads', { remote_path: dp })
await probe(PLAIN, 'POST', '/api/downloads/cancel', { id: download.json?.task_id })
await probe(PLAIN, 'POST', '/api/downloads/local', { paths: [fp], local_dir: 'C:/probe' })
await probe(PLAIN, 'POST', '/api/transfers/cancel', { id: download.json?.task_id })
await probe(PLAIN, 'POST', '/api/transfers/cancel', { id: 'no-such-task' })
await probe(PLAIN, 'POST', '/api/upload', multipart('/', 'probe.txt'))
const begin = await probe(PLAIN, 'POST', '/api/upload/begin', {
  path: '/',
  files: [{ name: 'probe.txt', size: 3 }],
})
await probe(PLAIN, 'POST', `/api/upload?task=${begin.json?.task_id}`, multipart('/', 'probe.txt'))
await probe(PLAIN, 'POST', '/api/upload/local', { local_path: 'C:/probe/probe.txt', remote_dir: '/' })
await probe(PLAIN, 'POST', '/api/dialog/pick', { kind: 'files' })

// 账号实例（根默认是 /相册）：账号能走的路由各发一次，外加几条按权限该被拒的（错误体）
for (const A of [ACCOUNT, ACCOUNT_DEL]) {
  const status = await probe(A, 'GET', '/api/auth/status')
  const r = status.json?.session?.root ?? '/'
  const sub = await probe(A, 'GET', `/api/files/list?path=${q(r)}`)
  const af = (sub.json?.items ?? []).find((i) => i.kind === 'file')
  await probe(A, 'GET', '/api/files/list?path=/')
  await probe(A, 'POST', '/api/files/mkdir', { path: `${r}/__probe` })
  await probe(A, 'POST', '/api/files/rename', { source: `${r}/__probe`, target_name: '__probe2' })
  await probe(A, 'POST', '/api/files/delete', { path: `${r}/__probe2`, recursive: true })
  if (af) await probe(A, 'GET', `/api/files/download?path=${q(`${r}/${af.name}`)}`)
  await probe(A, 'GET', '/api/gallery')
  await probe(A, 'GET', '/api/recycle')
  await probe(A, 'POST', '/api/upload/begin', { path: r, files: [{ name: '__probe.txt', size: 3 }] })
  await probe(A, 'POST', '/api/upload', multipart(r, '__probe.txt'))
  const ad = await probe(A, 'POST', '/api/downloads', { remote_path: r })
  await probe(A, 'GET', '/api/transfers')
  await probe(A, 'POST', '/api/transfers/cancel', { id: ad.json?.task_id })
  await probe(A, 'GET', '/api/system/info')
  await probe(A, 'GET', '/api/sync/tasks')
}

// ---------- 等定时器驱动的事件发完（演示任务在启动 2 秒后开始；各任务约 2 秒走完）----------
await sleep(6500)
for (const req of Object.values(sseReqs)) req.destroy()

// ---------- 报告 ----------
const bad = rows.filter((r) => !r.ok)
const fmt = (r) =>
  `  ${r.ok ? '✓' : '✗'}  :${String(r.port).slice(-2)} ${r.method.padEnd(6)} ${r.path.padEnd(30)} ${String(r.status).padEnd(3)} ${r.type}`
const printRow = (r) => {
  console.log(fmt(r))
  for (const e of r.errors.slice(0, 6)) console.log(`        ${e}`)
  if (r.errors.length > 6) console.log(`        …共 ${r.errors.length} 条`)
}
if (VERBOSE) for (const r of rows) printRow(r)
else for (const r of bad) printRow(r)

const shapes = new Map()
let eventTotal = 0
let eventBad = 0
for (const list of Object.values(events)) {
  for (const raw of list) {
    eventTotal++
    let obj
    try {
      obj = JSON.parse(raw)
    } catch {
      eventBad++
      shapes.set('不是合法的 JSON', (shapes.get('不是合法的 JSON') ?? 0) + 1)
      continue
    }
    if (eventValidator(obj)) continue
    eventBad++
    const key = `${(eventValidator.errors ?? []).map((e) => `${e.instancePath || '/'} ${e.message}`).join('；')} ← ${obj.kind}/${obj.status}`
    shapes.set(key, (shapes.get(key) ?? 0) + 1)
  }
}
// 契约路由的覆盖 = 请求命中过的 + 事件采集覆盖到的 GET /api/events；没覆盖到的只列出、不计失败
const hit = new Set(rows.map((r) => r.route).filter(Boolean))
if (eventTotal > 0) hit.add(`${eventRoute.method} ${eventRoute.path}`)
const uncovered = matchers.map((m) => `${m.method} ${m.path}`).filter((route) => !hit.has(route))
console.log(
  `HTTP：${rows.length} 次请求，不符 ${bad.length} 次；契约里没被请求到的响应路由 ${uncovered.length} 条${uncovered.length ? '：' + uncovered.join('、') : ''}`
)
console.log(`SSE：共 ${eventTotal} 条事件，不符 ${eventBad} 条`)
for (const [k, n] of shapes) console.log(`   ${n}×  ${k}`)
const nameOf = (raw) => {
  try {
    return String(JSON.parse(raw).name ?? '')
  } catch {
    return ''
  }
}
const demoLeaks = [ACCOUNT, ACCOUNT_DEL].reduce(
  (n, p) => n + events[p].filter((raw) => nameOf(raw).startsWith('演示_')).length,
  0
)
const behaviours = [
  [`普通实例的 SSE 连接收到事件（收到 ${events[PLAIN].length} 条）`, events[PLAIN].length > 0],
  [`账号实例没有收到本机任务的演示事件（收到 ${demoLeaks} 条）`, demoLeaks === 0],
]
console.log(`行为断言：${behaviours.length} 条，不符 ${behaviours.filter(([, ok]) => !ok).length} 条`)
for (const [label, ok] of behaviours) console.log(`   ${ok ? '✓' : '✗'}  ${label}`)
for (const i of INSTANCES) console.log(`   :${i.port} ${i.label} 共收到 ${events[i.port].length} 条事件`)

stopAll()
await sleep(300)
const failed = bad.length + eventBad + behaviours.filter(([, ok]) => !ok).length
console.log(failed ? `\nmock 契约体检未通过：${failed} 处不符` : '\nmock 契约体检通过')
process.exit(failed ? 1 : 0)
