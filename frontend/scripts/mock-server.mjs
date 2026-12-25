// 极简 mock API：http://127.0.0.1:13901
// 用法：node scripts/mock-server.mjs
// 可用环境变量 CIRRUS_MOCK_PORT 换端口（默认 13901 不变）
// 配合 vite dev：CIRRUS_API_TARGET=http://127.0.0.1:13901 npm run dev
//
// 账号会话模拟（用于验证受限的远程形态）：设 CIRRUS_MOCK_SESSION=account 后，
// /api/auth/status 的 session 变成账号形态（名字 / 根文件夹 / 权限可用
// CIRRUS_MOCK_SESSION_NAME / CIRRUS_MOCK_SESSION_ROOT / CIRRUS_MOCK_SESSION_PERMS
// 覆盖），并且模拟后端对该账号的拒绝：新建文件夹 / 上传要「写」，改名 / 移动 / 复制
// 要「覆盖改」，删除 / 回收站要「删除」（回收站还要求根为全盘），没有「覆盖改」的账号上传
// 已存在的名字整请求 403，系统 / 同步 / 登录接口一律拒绝、根文件夹之外的路径一律 403。
// 不设这些变量时行为与从前完全一样。
//
// 契约自校验：mock 对自己发出的每个 JSON 响应（json() 是唯一出口，ok / bad 都经它）与每条
// SSE 事件（sseSend()）按 frontend/src/api/contract.schema.json（Rust 侧生成的接口契约）校验：
// 2xx 按该路由的响应类型，非 2xx 的 JSON 按 x-cirrus-error 指向的错误体，SSE 事件按
// GET /api/events 的响应类型（对象就是要发的形状，不论当时有没有连接都校验）。
// 违规不拦截响应（开发联调不能被卡住），只记录：按「路由 + 类型 + 错误位置」合并计数，
// 每条新出现的违规 console.warn 一次。报告端点（自己不参与校验）：
//   GET  /api/__contract        → 报告，形状：
//     { schema_ok,                    // 契约与 Ajv 是否加载成功（false 时其余字段无意义）
//       checked_responses,            // 已校验的 JSON 响应数（2xx 与错误响应都算）
//       checked_events,               // 已校验的 SSE 事件数
//       violations: [{ route, type, count, errors }],
//                                     // route = 「METHOD /api/x」或「SSE 事件」，type = 期望的
//                                     // 类型名，count = 该违规出现的次数，errors = Ajv 的
//                                     // 「位置 + 原因」（首次出现那份，如
//                                     // 「/ must have required property 'task_id'」）
//       routes: [{ route, type, hits }],   // 每条契约响应路由被校验过的次数
//       uncovered: [route] }               // 一次都没被校验过的契约路由（只列出、不计失败）
//   POST /api/__contract/reset  → 清空报告（冒烟每次运行从干净状态开始）
import { deflateSync } from 'node:zlib'
import { createServer } from 'node:http'
import { isIPv4, isIPv6 } from 'node:net'
import { join } from 'node:path'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import Ajv2020 from 'ajv/dist/2020.js'

// ---------- 契约自校验 ----------
const CONTRACT_BASE = '/api/__contract'

// schema 是 draft 2020-12（从 ajv/dist/2020.js 引入），没有 $id：addSchema 起个名字后用
// 「名字#/$defs/类型」取校验函数。Ajv 8.20 默认 strict 连 x- 前缀的自定义关键字也拒绝
// （x-cirrus-routes / x-cirrus-error），strictSchema: false 只放宽「未知关键字」这一项。
const contract = (() => {
  try {
    const schema = JSON.parse(
      readFileSync(fileURLToPath(new URL('../src/api/contract.schema.json', import.meta.url)), 'utf8')
    )
    const ajv = new Ajv2020({ allErrors: true, strictSchema: false })
    ajv.addSchema(schema, 'cirrus-contract')
    const validators = new Map()
    const validatorOf = (type) => {
      let v = validators.get(type)
      if (!v) {
        v = ajv.getSchema(`cirrus-contract#/$defs/${type}`)
        validators.set(type, v)
      }
      return v
    }
    // 路由 path 里的 {id} 段匹配一段不含 / 的字符（axum 的写法）
    const toRe = (path) =>
      new RegExp('^' + path.replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/\\\{[^}]+\\\}/g, '[^/]+') + '/?$')
    const matchers = schema['x-cirrus-routes'].filter((r) => r.dir === 'res').map((r) => ({ ...r, re: toRe(r.path) }))
    const eventRoute = matchers.find((m) => m.method === 'GET' && m.path === '/api/events')
    return {
      schemaOk: true,
      errorName: schema['x-cirrus-error'],
      errorValidator: validatorOf(schema['x-cirrus-error']),
      eventTypeName: eventRoute?.type ?? '',
      eventValidator: eventRoute ? validatorOf(eventRoute.type) : null,
      matchers,
      // 「当前请求是哪条契约路由」：按方法 + 路径匹配 dir: 'res' 的条目
      typeOf(method, pathname) {
        return matchers.find((m) => m.method === method && m.re.test(pathname))
      },
      validatorOf,
    }
  } catch (err) {
    // 契约 / Ajv 不可用时 mock 照常工作（开发联调不能被卡住），只是不校验
    console.warn(`[contract] 契约自校验不可用（${err?.message ?? err}），mock 照常工作但不再校验响应`)
    return {
      schemaOk: false,
      errorName: '',
      errorValidator: null,
      eventTypeName: '',
      eventValidator: null,
      matchers: [],
      typeOf: () => undefined,
      validatorOf: () => null,
    }
  }
})()

const contractReport = {
  checkedResponses: 0,
  checkedEvents: 0,
  violations: new Map(), // key（路由 + 类型 + 错误位置）→ { route, type, count, errors }
  routeHits: new Map(), // 'METHOD path' → 该契约路由被校验过的响应数
}

/**
 * 校验一个响应对象，违规只记录不拦截。
 * - method / pathname：用来找契约路由（SSE 事件不用，固定按 GET /api/events 的类型）；
 * - status：2xx 用路由的响应类型，非 2xx 的 JSON 用错误体类型；
 * - sse = true：这是 sseSend() 要广播的事件，计入事件数。
 */
function contractCheck(method, pathname, status, obj, sse = false) {
  if (!contract.schemaOk) return
  if (!sse && pathname.startsWith(CONTRACT_BASE)) return // 报告端点自己不参与校验
  let route = ''
  let typeName = ''
  let validate = null
  if (sse) {
    route = 'SSE 事件'
    typeName = contract.eventTypeName
    validate = contract.eventValidator
    contractReport.checkedEvents++
  } else {
    const matched = contract.typeOf(method, pathname)
    if (!matched) return // 契约里没有的路由（mock 自己的辅助端点等）不校验
    route = `${method} ${matched.path}`
    const isOk = status >= 200 && status < 300
    typeName = isOk ? matched.type : contract.errorName
    validate = isOk ? contract.validatorOf(matched.type) : contract.errorValidator
    contractReport.checkedResponses++
    contractReport.routeHits.set(route, (contractReport.routeHits.get(route) ?? 0) + 1)
  }
  if (!validate || validate(obj)) return
  const errors = (validate.errors ?? []).map((e) => `${e.instancePath || '/'} ${e.message}`)
  // 合并时抹平路径里的数组下标：/items/0 与 /items/3 的同一种不符是一条违规，不是两条
  const key = `${route} → ${typeName} :: ${errors.map((e) => e.replace(/\/\d+(?=\/|\s)/g, '/*')).join(' | ')}`
  const seen = contractReport.violations.get(key)
  if (seen) {
    seen.count++ // 同一条违规合并计数，别刷屏
    return
  }
  contractReport.violations.set(key, { route, type: typeName, count: 1, errors })
  console.warn(`[contract] ${sse ? 'SSE 事件' : '响应'}不符契约：${route} 期望 ${typeName} —— ${errors.join('；')}`)
}

/** GET /api/__contract 的报告（形状也是文件头「契约自校验」一节的对外承诺）：
 *   { schema_ok, checked_responses, checked_events,
 *     violations: [{ route, type, count, errors }],  // errors = Ajv 的「位置 + 原因」，首次出现那份
 *     routes: [{ route, type, hits }],               // 每条契约响应路由被校验过的次数
 *     uncovered: [route] }                           // 一次都没被校验过的路由（只列出、不计失败）
 */
function contractReportView() {
  const routes = contract.matchers
    .map((m) => ({
      route: `${m.method} ${m.path}`,
      type: m.type,
      hits: contractReport.routeHits.get(`${m.method} ${m.path}`) ?? 0,
    }))
    .sort((a, b) => (a.route < b.route ? -1 : a.route > b.route ? 1 : 0))
  return {
    schema_ok: contract.schemaOk,
    checked_responses: contractReport.checkedResponses,
    checked_events: contractReport.checkedEvents,
    violations: [...contractReport.violations.values()].map((v) => ({
      route: v.route,
      type: v.type,
      count: v.count,
      errors: [...v.errors],
    })),
    routes,
    uncovered: routes.filter((r) => r.hits === 0).map((r) => r.route),
  }
}

function contractReportReset() {
  contractReport.checkedResponses = 0
  contractReport.checkedEvents = 0
  contractReport.violations.clear()
  contractReport.routeHits.clear()
}

const PORT = Number(process.env.CIRRUS_MOCK_PORT) || 13901
// 真实后端的数据目录在 %LOCALAPPDATA%\cirrus；这里按本机环境拼，不写死某个用户名
const LOCAL_DATA = join(process.env.LOCALAPPDATA ?? process.env.HOME ?? '.', 'cirrus')
// 配置目录（真实后端在 %APPDATA%\cirrus）：mock 没有配置文件，只是 /api/system/info 的展示值
const CONFIG_DATA = join(process.env.APPDATA ?? process.env.HOME ?? '.', 'cirrus')

// ---------- 内存文件树 ----------
// dirs: Map<dirPath, Map<name, item>>
const now = Date.now()
const iso = (offsetDays = 0) => new Date(now - offsetDays * 86400e3).toISOString()

function file(name, size, ageDays = 1) {
  // content_hash 按云端惯例配对算法（cloud139 只认 SHA256 配合法哈希）；缩略图直链没有，恒 null
  return {
    name,
    kind: 'file',
    size,
    modified: iso(ageDays),
    content_hash: `hash-${name}`,
    content_hash_algorithm: 'SHA256',
    thumb_url: null,
  }
}
function dir(name, ageDays = 3) {
  // 目录没有内容摘要与缩略图（真实后端发 null，键恒在）
  return {
    name,
    kind: 'dir',
    size: 0,
    modified: iso(ageDays),
    content_hash: null,
    content_hash_algorithm: null,
    thumb_url: null,
  }
}

const dirs = new Map()
function ensureDir(path) {
  if (!dirs.has(path)) dirs.set(path, new Map())
  return dirs.get(path)
}
function parentOf(path) {
  if (path === '/') return null
  const idx = path.lastIndexOf('/')
  return idx <= 0 ? '/' : path.slice(0, idx)
}
/** 上传子路径是否安全（照 src/api/upload.rs::sub_path_in_scope）：相对路径、不含点段 */
function safeUploadSubPath(raw) {
  return (
    raw.length > 0 &&
    !raw.startsWith('/') &&
    !raw.includes('\\') &&
    raw.split('/').every((seg) => seg !== '.' && seg !== '..')
  )
}
function baseName(path) {
  const t = path.length > 1 && path.endsWith('/') ? path.slice(0, -1) : path
  const idx = t.lastIndexOf('/')
  return idx === -1 ? t : t.slice(idx + 1)
}
function addFile(path, size, ageDays) {
  const parent = ensureDir(parentOf(path))
  parent.set(baseName(path), file(baseName(path), size, ageDays))
}
function addDir(path, ageDays) {
  ensureDir(path)
  const parent = ensureDir(parentOf(path))
  parent.set(baseName(path), dir(baseName(path), ageDays))
}

// 根目录
addDir('/文档', 0.5)
addDir('/图片', 2)
addDir('/音乐', 5)
addDir('/视频', 1)
addDir('/备份', 10)
addFile('/readme.txt', 1024 * 3, 0.2)
addFile('/年度总结.md', 45 * 1024, 0.1)

// /文档
addFile('/文档/工作计划.txt', 18 * 1024, 0.3)
addFile('/文档/会议记录.md', 12 * 1024, 1.2)
addFile('/文档/预算表.csv', 2048 * 1024, 2)
addDir('/文档/项目报告', 1)
addFile('/文档/项目报告/阶段一.pdf', 5 * 1024 * 1024, 1.5)
addFile('/文档/项目报告/阶段二.pdf', 7 * 1024 * 1024, 0.8)

// /图片
addFile('/图片/风景.jpg', 4 * 1024 * 1024, 0.4)
addFile('/图片/猫.png', 2 * 1024 * 1024, 3)
addFile('/图片/壁纸.webp', 6 * 1024 * 1024, 7)
addDir('/图片/旅行', 4)
addFile('/图片/旅行/beach.jpg', 8 * 1024 * 1024, 4)

// /音乐
addFile('/音乐/demo.mp3', 9 * 1024 * 1024, 2)
addFile('/音乐/无损.flac', 40 * 1024 * 1024, 6)

// /视频
addFile('/视频/演示.mp4', 120 * 1024 * 1024, 1.1)

// 富数据（仅 CIRRUS_MOCK_RICH=1 时生效）：/相册 多月份媒体，让图片页有多个月份分节可看。
// 不设该变量时种子树与基础形态完全一致（冒烟脚本依赖）。
if (process.env.CIRRUS_MOCK_RICH === '1') {
  addDir('/相册', 0.4)
  addDir('/相册/2025 夏', 0.5)
  /** 与 file() 相同，但直接指定 modified（贴近真实后端的 `YYYY-MM-DD HH:MM:SS` 格式） */
  const fileAt = (name, size, modified) => ({
    name,
    kind: 'file',
    size,
    modified,
    content_hash: `hash-${name}`,
    content_hash_algorithm: 'SHA256',
    thumb_url: null,
  })
  const addFileAt = (path, size, modified) => {
    ensureDir(parentOf(path)).set(baseName(path), fileAt(baseName(path), size, modified))
  }
  // 7 个月份分节：2026-12 最多，往前到 2025-07；共 84 项、其中视频 10 个
  const plan = [
    { month: '2026-12', count: 30, videos: 3 },
    { month: '2026-11', count: 14, videos: 2 },
    { month: '2026-10', count: 10, videos: 1 },
    { month: '2026-09', count: 8, videos: 1 },
    { month: '2026-08', count: 7, videos: 1 },
    { month: '2026-07', count: 6, videos: 1 },
    { month: '2025-07', count: 9, videos: 1, dir: '/相册/2025 夏' },
  ]
  const exts = ['jpg', 'png', 'jpg', 'heic', 'jpg', 'gif', 'png', 'jpg', 'heic', 'jpg']
  let seq = 0
  for (const p of plan) {
    for (let i = 0; i < p.count; i++) {
      seq += 1
      const isVideo = i < p.videos
      const ext = isVideo ? 'mp4' : exts[seq % exts.length]
      const name = isVideo ? `视频_${String(seq).padStart(2, '0')}.mp4` : `照片_${String(seq).padStart(2, '0')}.${ext}`
      const at = (n) => String(n).padStart(2, '0')
      const day = at(((i * 3) % 28) + 1)
      const modified = `${p.month}-${day} ${at(8 + (seq % 12))}:${at((seq * 7) % 60)}:00`
      addFileAt(`${p.dir ?? '/相册'}/${name}`, (1.2 + (seq % 7)) * 1024 * 1024, modified)
    }
  }
}

let loggedIn = true
const account = 'mock_user@139.com'

// ---------- 账号（内存状态）：全局的「名字 + 密码 + 根文件夹 + 一组权限」 ----------
// 四级权限，按此顺序输出；隐含链（照后端契约）：删除 ⇒ 覆盖改 ⇒ 写 ⇒ 读。
// 旧名（dav-read / dav-write / web / web-upload / web-delete / web-manage）读入时折算，
// 与后端配置迁移一致。
const PERMISSION_ORDER = ['read', 'write', 'overwrite', 'delete']
const PERMISSION_ALIASES = {
  'dav-read': 'read',
  web: 'read',
  'web-upload': 'write',
  'dav-write': 'delete',
  'web-delete': 'delete',
  'web-manage': 'delete',
}
const IMPLIED_PERMISSIONS = {
  write: 'read',
  overwrite: 'write',
  delete: 'overwrite',
}
const MAX_ACCOUNTS = 64
const accounts = []
// 种子账号（与开发环境的常用配置等价）：名字 / 根 / 五种权限全有
accounts.push({
  id: 'seedui01',
  name: 'demoUser',
  password_set: true,
  root: '/共享目录/demoUser',
  permissions: [...PERMISSION_ORDER],
})

const webdav = { enabled: false }
function webdavStatus() {
  return { enabled: webdav.enabled }
}
const hasDavAccount = () => accounts.some((a) => a.permissions.includes('read'))

/** 账号响应体：不回传密码，只给 password_set */
function accountView(a) {
  return { id: a.id, name: a.name, root: a.root, permissions: a.permissions, password_set: a.password_set }
}

/** 登录名：trim 后非空、不含冒号、不占用远程主人的保留名 admin、全部账号之间大小写不敏感地唯一 */
function validateUserName(raw, excludeId) {
  const name = String(raw ?? '').trim()
  if (!name) return { error: '用户名不能为空' }
  if (name.includes(':')) return { error: '用户名不能包含冒号' }
  const lower = name.toLowerCase()
  // 保留名出现之前就在配置里的同名账号不迁移：原样保存（名字没变）放行
  const keepsOwnName = excludeId && accounts.some((a) => a.id === excludeId && a.name === name)
  if (lower === 'admin' && !keepsOwnName) {
    return { error: 'admin 是远程主人的保留用户名，不能用作账号名' }
  }
  if (accounts.some((a) => a.id !== excludeId && a.name.toLowerCase() === lower)) {
    return { error: '用户名已存在' }
  }
  return { name }
}

/** 根目录：以 / 开头，合并多余 /、去尾 /，拒绝 . / .. 段 */
function normalizeRoot(raw) {
  const trimmed = String(raw ?? '').trim()
  if (!trimmed.startsWith('/')) return { error: '根目录必须以 / 开头' }
  const segments = []
  for (const seg of trimmed.split('/')) {
    if (!seg) continue
    if (seg === '.' || seg === '..') return { error: '根目录不能包含 . 或 .. 段' }
    segments.push(seg)
  }
  return { root: segments.length ? `/${segments.join('/')}` : '/' }
}

/** 权限：去重、补齐隐含项、按固定顺序输出；空集合与不认识的名字都是错误（旧名折算成四级） */
function normalizePermissions(raw) {
  if (!Array.isArray(raw)) return { error: '权限无效' }
  const set = new Set()
  for (const item of raw) {
    const canonical = PERMISSION_ALIASES[item] ?? (PERMISSION_ORDER.includes(item) ? item : undefined)
    if (!canonical) return { error: '包含未知权限' }
    set.add(canonical)
  }
  if (!set.size) return { error: '至少选择一项权限' }
  for (;;) {
    let grew = false
    for (const [perm, implied] of Object.entries(IMPLIED_PERMISSIONS)) {
      if (set.has(perm) && !set.has(implied)) {
        set.add(implied)
        grew = true
      }
    }
    if (!grew) break
  }
  return { permissions: PERMISSION_ORDER.filter((p) => set.has(p)) }
}

/** 与现有账号不冲突的 8 位小写字母数字 id */
function freshAccountId() {
  const alphabet = 'abcdefghijklmnopqrstuvwxyz0123456789'
  for (;;) {
    let id = ''
    for (let i = 0; i < 8; i++) id += alphabet[Math.floor(Math.random() * alphabet.length)]
    if (accounts.every((a) => a.id !== id)) return id
  }
}

// ---------- 账号会话模拟（默认关闭，见文件头注释） ----------
const SESSION_MODE = process.env.CIRRUS_MOCK_SESSION === 'account'
const SESSION_NAME = process.env.CIRRUS_MOCK_SESSION_NAME || 'demo'
const SESSION_ROOT = (() => {
  const raw = process.env.CIRRUS_MOCK_SESSION_ROOT || '/相册'
  const segments = []
  for (const seg of raw.split('/')) {
    if (!seg || seg === '.') continue
    if (seg === '..') segments.pop()
    else segments.push(seg)
  }
  return segments.length ? `/${segments.join('/')}` : '/'
})()
const SESSION_PERMS = expandPerms(
  (process.env.CIRRUS_MOCK_SESSION_PERMS ?? 'read')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
)

/** 生效权限要含全部隐含项（照后端：删除 ⇒ 覆盖改 ⇒ 写 ⇒ 读）：环境变量只写叶子也展开；旧名先折算 */
function expandPerms(list) {
  const set = new Set(list.map((p) => PERMISSION_ALIASES[p] ?? p))
  for (;;) {
    let grew = false
    for (const [perm, implied] of Object.entries(IMPLIED_PERMISSIONS)) {
      if (set.has(perm) && !set.has(implied)) {
        set.add(implied)
        grew = true
      }
    }
    if (!grew) break
  }
  return PERMISSION_ORDER.filter((p) => set.has(p))
}

// 账号会话的根目录要真实存在、里面有可见条目（页面与探针都要用）；不设账号会话时种子树不变
if (SESSION_MODE) {
  ensureDir(SESSION_ROOT)
  if (SESSION_ROOT !== '/') {
    ensureDir(parentOf(SESSION_ROOT)).set(baseName(SESSION_ROOT), dir(baseName(SESSION_ROOT), 1))
  }
  addFile(`${SESSION_ROOT}/账号样本.txt`, 4096, 0.2)
  addFile(`${SESSION_ROOT}/账号照片.jpg`, 3 * 1024 * 1024, 1.5)
  addDir(`${SESSION_ROOT}/账号子目录`, 2)
}

const isLoopbackHost = (host) => {
  const h = String(host ?? '').toLowerCase()
  const name = h.startsWith('[') ? h.slice(0, h.indexOf(']') + 1) : h.replace(/:\d+$/, '')
  return (
    name === '127.0.0.1' || name === 'localhost' || name === '::1' || name === '[::1]' || name.endsWith('.localhost')
  )
}

/** 按请求的 Host 组装 session：账号模式恒为账号；否则本机回环名 = local、其余 = owner */
function sessionFor(req) {
  if (SESSION_MODE) {
    return { kind: 'account', name: SESSION_NAME, root: SESSION_ROOT, permissions: [...SESSION_PERMS] }
  }
  const kind = isLoopbackHost(req.headers.host) ? 'local' : 'owner'
  return { kind, name: null, root: '/', permissions: [...PERMISSION_ORDER] }
}

/** 规范化任意云端路径：合并多余 /、解析 . 与 .. 段 */
function resolvePathScope(raw) {
  const segments = []
  for (const seg of String(raw ?? '').split('/')) {
    if (!seg || seg === '.') continue
    if (seg === '..') segments.pop()
    else segments.push(seg)
  }
  return `/${segments.join('/')}`
}
const inSessionRoot = (raw) => {
  if (SESSION_ROOT === '/') return true
  const norm = resolvePathScope(raw)
  return norm === SESSION_ROOT || norm.startsWith(`${SESSION_ROOT}/`)
}

// ---------- 远程访问（内存状态，默认全部关闭） ----------
const remote = {
  enabled: false,
  allowed_ips: [],
  allowed_hosts: [],
  password_set: false,
}
function remoteStatus() {
  return { ...remote }
}

/** 白名单 IP 项：合法 IPv4 / IPv6 地址或 CIDR（掩码按地址族限范围） */
function validIpOrCidr(raw) {
  const s = String(raw ?? '').trim()
  if (!s) return false
  const slash = s.indexOf('/')
  if (slash !== s.lastIndexOf('/')) return false
  const ip = slash === -1 ? s : s.slice(0, slash)
  const v4 = isIPv4(ip)
  const v6 = isIPv6(ip)
  if (!v4 && !v6) return false
  if (slash === -1) return true
  const maskText = s.slice(slash + 1)
  if (!/^\d+$/.test(maskText)) return false
  const mask = Number(maskText)
  return v4 ? mask <= 32 : mask <= 128
}

/** 白名单域名项：合法主机名（字母 / 数字 / - / .，不带 scheme、路径、端口） */
function validHost(raw) {
  const s = String(raw ?? '')
    .trim()
    .toLowerCase()
  if (!s || s.length > 253) return false
  // 逐段字母数字开头结尾、中间可含 -；拒绝空段、scheme、路径、端口
  return /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*$/.test(s)
}

// ---------- 应用设置 / 同步任务（内存状态） ----------
const appSettings = { auto_open: true, autostart: false }
const syncTasks = []
// 生成过的一次性同步计划（plan_id → { name, target }）：/api/sync/execute 按它建任务
const syncPlans = new Map()

/** 同步任务的位置说明（照 src/api/sync_tasks/run.rs::target_text）：「源 → 目标」 */
function syncTargetText(t) {
  return t.direction === 'download' ? `${t.cloud_dir} → ${t.local_dir}` : `${t.local_dir} → ${t.cloud_dir}`
}

/** 与真实后端一致：interval 最小 5 分钟；download 方向不允许开启文件夹监控 */
function normalizeTask(body) {
  const direction = body.direction === 'download' ? 'download' : 'upload'
  if (!String(body.local_dir ?? '').trim()) return { error: '本地目录不能为空' }
  if (!String(body.cloud_dir ?? '').trim()) return { error: '云端目录不能为空' }
  let schedule =
    body.schedule?.type === 'interval' || body.schedule?.type === 'daily' ? body.schedule : { type: 'manual' }
  if (schedule.type === 'interval') schedule = { type: 'interval', minutes: Math.max(5, Number(schedule.minutes) || 5) }
  return {
    name: String(body.name ?? '').trim(),
    direction,
    local_dir: String(body.local_dir).trim(),
    cloud_dir: String(body.cloud_dir).trim(),
    recursive: body.recursive !== false,
    delete: Boolean(body.delete),
    exclude: Array.isArray(body.exclude) ? body.exclude.map(String) : [],
    schedule,
    watch: direction === 'upload' && Boolean(body.watch),
  }
}
function syncTaskView(t) {
  const next = t.schedule?.type === 'interval' ? new Date(Date.now() + t.schedule.minutes * 60e3).toISOString() : null
  return { ...t, running: false, run_task_id: null, last_run: null, next_run: next, last_error: null }
}

/** 同步任务运行历史（mock：每个任务两条固定样本，字段与 Rust 契约一致） */
const syncRuns = new Map()
function syncRunsFor(task) {
  if (!syncRuns.has(task.id)) {
    const now = Date.now()
    const base = {
      task_id: task.id,
      task_name: task.name || '同步',
      direction: task.direction,
      local_dir: task.local_dir,
      cloud_dir: task.cloud_dir,
      uploaded: 0,
      downloaded: 0,
      deleted: 0,
      skipped: 0,
      failures: [],
    }
    syncRuns.set(task.id, [
      {
        ...base,
        id: 2,
        trigger: 'schedule',
        status: 'failed',
        at: new Date(now - 60e3).toISOString(),
        duration_ms: 3120,
        message: '准备云端目标目录：HTTP 错误: error sending request',
        failed: 0,
        failures: [{ path: 'a.jpg', error: '网络断开', retries: 2 }],
      },
      {
        ...base,
        id: 1,
        trigger: 'manual',
        status: 'ok',
        at: new Date(now - 86400e3).toISOString(),
        duration_ms: 1280,
        message: null,
        uploaded: 3,
        failed: 0,
      },
    ])
  }
  return syncRuns.get(task.id)
}

// ---------- 回收站（内存态，重启即清空） ----------
const recycleItems = []
function addRecycle(name, isDir, size, ageDays, remainingDays) {
  recycleItems.push({
    id: `rc-${recycleItems.length + 1}`,
    name,
    is_dir: isDir,
    size,
    trashed_at: iso(ageDays),
    remaining_days: remainingDays,
  })
}
addRecycle('旧项目归档', true, 0, 1, 3)
addRecycle('会议记录-旧版.md', false, 18 * 1024, 2, 7)
addRecycle('壁纸-旧.webp', false, 5 * 1024 * 1024, 4, null)
addRecycle('临时素材', true, 0, 6, null)
addRecycle('demo-old.mp3', false, 7 * 1024 * 1024, 9, 13)
// 补足到 100+ 条：默认 limit=100 时能看到「加载更多」
for (let i = 1; i <= 110; i++) {
  addRecycle(`批量清理-${String(i).padStart(3, '0')}.log`, false, 4 * 1024, i % 30, i % 5 === 0 ? null : (i % 30) + 1)
}
/** 还原 / 彻底删除在 mock 里都是从列表移除 */
function removeRecycleByIds(ids) {
  const gone = new Set(ids.map(String))
  for (let i = recycleItems.length - 1; i >= 0; i--) {
    if (gone.has(recycleItems[i].id)) recycleItems.splice(i, 1)
  }
}

// ---------- SSE ----------
const sseClients = new Set()
/**
 * 广播一条 SSE 事件（TransferView 形状）。owner = 事件归属的会话侧（'local' 本机任务 /
 * 'account' 账号任务）：账号会话的实例只推送账号自己的事件，与后端「传输任务按发起账号
 * 隔离」一致。对象就是要发的形状：不论有没有连接都按契约校验。
 */
function sseSend(obj, owner = 'local') {
  contractCheck('GET', '/api/events', 200, obj, true)
  if (SESSION_MODE && owner !== 'account') return
  const data = `data: ${JSON.stringify(obj)}\n\n`
  for (const res of sseClients) res.write(data)
}

const transfers = new Map() // id -> task
let taskSeq = 0

/** 任务的对外视图（TransferView）：owner / timer 是 mock 的内部字段，不外发 */
function transferView(t) {
  return {
    id: t.id,
    kind: t.kind,
    name: t.name,
    target: t.target,
    total: t.total,
    processed: t.processed,
    confirmed: t.confirmed,
    status: t.status,
    createdAt: t.createdAt,
    error: t.error,
    note: t.note,
  }
}
const emitTask = (t) => sseSend(transferView(t), t.owner)

function makeTask(name, total, kind, target, owner = SESSION_MODE ? 'account' : 'local') {
  const id = `mock-${kind}-${++taskSeq}`
  // owner：发起会话（账号会话只看得到自己的任务，见 transferView 上面的注释）；
  // timer：演示进度的定时器，取消任务时要停（不然它会把取消了的任务又推到 finished）
  const task = {
    id,
    kind,
    name,
    target,
    total,
    processed: 0,
    confirmed: 0,
    status: 'running',
    error: null,
    note: null,
    createdAt: Date.now(),
    owner,
    timer: null,
  }
  transfers.set(id, task)
  // 模拟进度：~2s 完成
  const steps = 10
  let step = 0
  task.timer = setInterval(() => {
    step += 1
    if (step >= steps) {
      task.processed = total
      task.status = 'finished'
      emitTask(task)
      clearInterval(task.timer)
    } else {
      task.processed = Math.round((total * step) / steps)
      emitTask(task)
    }
  }, 200)
  return task
}

// 演示任务（启动 2s 后推送一次完整进度演示；恒是本机任务，账号会话看不到它）
setTimeout(() => {
  makeTask('演示_云端备份.mp4', 88 * 1024 * 1024, 'upload', '/文档', 'local')
}, 2000)

// ---------- 1x1 PNG（thumb/preview 用） ----------
const CRC_TABLE = (() => {
  const t = new Int32Array(256)
  for (let n = 0; n < 256; n++) {
    let c = n
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1
    t[n] = c
  }
  return t
})()
function crc32(buf) {
  let c = ~0
  for (const b of buf) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8)
  return ~c >>> 0
}
function chunk(type, data) {
  const len = Buffer.alloc(4)
  len.writeUInt32BE(data.length)
  const t = Buffer.from(type, 'ascii')
  const crc = Buffer.alloc(4)
  crc.writeUInt32BE(crc32(Buffer.concat([t, data])))
  return Buffer.concat([len, t, data, crc])
}
function tinyPng(r, g, b) {
  const w = 64
  const h = 64
  const raw = Buffer.alloc((w * 3 + 1) * h)
  for (let y = 0; y < h; y++) {
    raw[y * (w * 3 + 1)] = 0
    for (let x = 0; x < w; x++) {
      const i = y * (w * 3 + 1) + 1 + x * 3
      raw[i] = Math.round(r * (y / h) + 133 * (1 - y / h))
      raw[i + 1] = Math.round(g * (y / h) + 131 * (1 - y / h))
      raw[i + 2] = Math.round(b * (y / h) + 235 * (1 - y / h))
    }
  }
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(w, 0)
  ihdr.writeUInt32BE(h, 4)
  ihdr[8] = 8
  ihdr[9] = 2 // RGB
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0)),
  ])
}

// 缩略图占位：按 path 哈希出确定色相的 SVG 渐变（同一 path 每次结果一样），看得出网格效果
function hashHue(path) {
  let h = 5381
  for (let i = 0; i < path.length; i++) h = ((h * 33) ^ path.charCodeAt(i)) >>> 0
  return h % 360
}
function thumbSvg(path) {
  const hue = hashHue(path)
  const hue2 = (hue + 26) % 360
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300">` +
    `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">` +
    `<stop offset="0" stop-color="hsl(${hue} 60% 68%)"/>` +
    `<stop offset="1" stop-color="hsl(${hue2} 55% 46%)"/>` +
    `</linearGradient></defs>` +
    `<rect width="300" height="300" fill="url(#g)"/>` +
    // 柔和高光
    `<ellipse cx="86" cy="64" rx="190" ry="120" fill="hsl(${hue} 85% 94%)" opacity="0.3"/>` +
    `</svg>`
  )
}

// ---------- HTTP ----------
const json = (res, code, obj) => {
  // 每个响应都按契约校验一次（违规只记录，见文件头「契约自校验」）
  const req = res.req
  if (req) contractCheck(req.method, new URL(req.url, 'http://mock.local').pathname, code, obj)
  const body = JSON.stringify(obj)
  res.writeHead(code, { 'Content-Type': 'application/json; charset=utf-8' })
  res.end(body)
}
const ok = (res, obj = { ok: true }) => json(res, 200, obj)
// 错误码是字符串（照 src/error.rs：400 bad_request / 401 unauthorized /
// 403 forbidden / 404 not_found / 409 conflict / 500 internal）
const STATUS_ERROR_CODES = {
  400: 'bad_request',
  401: 'unauthorized',
  403: 'forbidden',
  404: 'not_found',
  409: 'conflict',
  500: 'internal',
}
const bad = (res, code, msg, errorCode = STATUS_ERROR_CODES[code] ?? 'internal') =>
  json(res, code, { code: errorCode, message: msg })

function listDir(path, page, pageSize) {
  const map = dirs.get(path)
  if (!map) return null
  const items = [...map.values()].sort((a, b) =>
    a.kind === b.kind ? a.name.localeCompare(b.name, 'zh-Hans-CN') : a.kind === 'dir' ? -1 : 1
  )
  const start = (page - 1) * pageSize
  return { path, total: items.length, items: items.slice(start, start + pageSize) }
}

function readBody(req) {
  return new Promise((resolve) => {
    const chunks = []
    req.on('data', (c) => chunks.push(c))
    req.on('end', () => resolve(Buffer.concat(chunks)))
  })
}

function readJson(req) {
  return readBody(req).then((buf) => {
    try {
      return JSON.parse(buf.toString('utf8') || '{}')
    } catch {
      return {}
    }
  })
}

function exists(path) {
  if (dirs.has(path)) return true
  const parent = dirs.get(parentOf(path))
  return Boolean(parent?.has(baseName(path)))
}

const server = createServer(async (req, res) => {
  // json() 要按「当前请求是哪条路由」找契约类型：把 req 挂到 res 上（Node 自己也会挂，显式赋值不依赖版本）
  res.req = req
  const url = new URL(req.url, `http://127.0.0.1:${PORT}`)
  const p = url.pathname
  const q = url.searchParams

  // 请求体在入口就开始缓存：账号会话的守卫与各分支可能都要读，而流只能读一次
  const bodyReady = new Promise((resolveBody) => {
    const chunks = []
    req.on('data', (c) => chunks.push(c))
    req.on('end', () => resolveBody(Buffer.concat(chunks)))
    req.on('error', () => resolveBody(Buffer.concat(chunks)))
  })
  const readBody = () => bodyReady
  const readJson = () =>
    bodyReady.then((buf) => {
      try {
        return JSON.parse(buf.toString('utf8') || '{}')
      } catch {
        return {}
      }
    })

  /** 账号会话的模拟拒绝：返回 null 放行，否则按 { status, code, message } 应答 */
  async function accountDeny() {
    const perms = SESSION_PERMS
    const isPost = req.method === 'POST'
    // 本机桌面能力（系统选择器 / 本机落盘 / 本机路径直传 / 打开窗口）：账号会话都是
    // 远程形态，后端一律 403 local_only（guard.rs 的 Access::LocalOnly）
    if (isPost && ['/api/upload/local', '/api/downloads/local', '/api/dialog/pick', '/api/system/open'].includes(p)) {
      return { status: 403, code: 'local_only', message: '仅本机可用' }
    }
    // 权限（照后端四级归类）：新建文件夹 / 上传新文件要「写」；改名 / 移动 / 复制
    // 要「覆盖改」；删除 / 回收站要「删除」（回收站还要求根为全盘）
    if (isPost && p === '/api/files/mkdir' && !perms.includes('write')) {
      return { status: 403, code: 'forbidden', message: '账号没有此权限' }
    }
    if (
      isPost &&
      ['/api/files/rename', '/api/files/move', '/api/files/copy'].includes(p) &&
      !perms.includes('overwrite')
    ) {
      return { status: 403, code: 'forbidden', message: '账号没有此权限' }
    }
    if (isPost && p === '/api/files/delete' && !perms.includes('delete')) {
      return { status: 403, code: 'forbidden', message: '账号没有此权限' }
    }
    if (p.startsWith('/api/recycle') && (SESSION_ROOT !== '/' || !perms.includes('delete'))) {
      return { status: 403, code: 'forbidden', message: '账号没有此权限' }
    }
    if (isPost && p === '/api/upload/begin') {
      // 上传登记（照 src/service/upload.rs::begin）：要「写」；目标目录与每个
      // 文件的子路径都要落在根文件夹内；没有「覆盖改」的账号落点已有同名条目就拒
      if (!perms.includes('write')) {
        return { status: 403, code: 'forbidden', message: '账号没有此权限' }
      }
      const body = await readJson()
      const target = String(body.path ?? '').trim() || '/'
      if (!inSessionRoot(target)) {
        return { status: 403, code: 'out_of_scope', message: '超出账号的根文件夹' }
      }
      const files = Array.isArray(body.files) ? body.files : []
      if (files.some((f) => !safeUploadSubPath(String(f?.name ?? '')))) {
        return { status: 403, code: 'out_of_scope', message: '超出账号的根文件夹' }
      }
      if (!perms.includes('overwrite')) {
        for (const f of files) {
          const full = resolvePathScope(`${target}/${f.name}`)
          const existing = dirs.get(parentOf(full))?.get(baseName(full))
          // 同名同大小 = 上次传上去的，后端跳过、不碰云端：不算撞
          if (existing && !(existing.kind === 'file' && existing.size === Number(f.size))) {
            return { status: 403, code: 'forbidden', message: `云端已有同名条目：${full}，该账号不能覆盖` }
          }
        }
      }
      return null
    }
    if (isPost && p === '/api/upload') {
      if (!perms.includes('write')) {
        return { status: 403, code: 'forbidden', message: '账号没有此权限' }
      }
      // multipart 也要过根限定（照 src/api/upload.rs）：path 字段（目标
      // 目录，缺省 /）必须在根文件夹内；账号会话还要求每个文件字段的子路径是安全的
      // 相对路径（后端会按它 mkdir_all 出云端父目录）
      const text = (await readBody()).toString('utf8')
      const field = text.match(/name="path"\r?\n\r?\n([\s\S]*?)\r?\n--/)
      const target = field ? field[1].trim() || '/' : '/'
      if (!inSessionRoot(target)) {
        return { status: 403, code: 'out_of_scope', message: '超出账号的根文件夹' }
      }
      const safeSubPath = safeUploadSubPath
      const fileNameOf = (raw) => {
        let decoded = raw
        try {
          decoded = decodeURIComponent(raw)
        } catch {
          /* 保持原样 */
        }
        return baseName(decoded.replace(/\\/g, '/'))
      }
      // 没有「覆盖改」的账号只允许上传目标位置不存在的名字（防篡改：不能顶掉已有条目）
      if (!perms.includes('overwrite')) {
        for (const m of text.matchAll(/filename="([^"]*)"/g)) {
          const raw = m[1]
          if (!raw || !safeSubPath(raw)) continue // 空字段后端当普通文本忽略；形状不合法交给下面的子路径检查
          const full = resolvePathScope(`${target}/${fileNameOf(raw)}`)
          if (dirs.get(parentOf(full))?.has(baseName(full))) {
            return { status: 403, code: 'forbidden', message: `目标目录已有同名条目：${baseName(full)}` }
          }
        }
      }
      for (const m of text.matchAll(/filename="([^"]*)"/g)) {
        // 空文件名的字段后端当作普通文本字段忽略，不做子路径检查
        if (m[1] && !safeSubPath(m[1])) {
          return { status: 403, code: 'out_of_scope', message: '超出账号的根文件夹' }
        }
      }
      return null
    }
    // 系统 / 同步 / 登录登出：账号会话一律拒绝
    if (
      p.startsWith('/api/system/') ||
      p.startsWith('/api/sync/') ||
      p.startsWith('/api/sync-tasks') ||
      (isPost && (p === '/api/auth/login' || p === '/api/auth/logout'))
    ) {
      return { status: 403, code: 'forbidden', message: '账号没有此权限' }
    }
    // 根范围：请求里的路径落在根文件夹之外一律拒绝（gallery 忽略传入 path，恒用根）
    if (SESSION_ROOT !== '/' && p !== '/api/gallery') {
      const candidates = []
      const qp = q.get('path')
      if (qp) candidates.push(qp)
      if (isPost && !p.startsWith('/api/upload')) {
        const body = await readJson()
        for (const key of ['path', 'source', 'target_dir', 'remote_path']) {
          if (typeof body[key] === 'string' && body[key]) candidates.push(body[key])
        }
        if (Array.isArray(body.sources)) {
          candidates.push(...body.sources.filter((s) => typeof s === 'string' && s))
        }
      }
      for (const raw of candidates) {
        if (!inSessionRoot(raw)) return { status: 403, code: 'out_of_scope', message: '超出账号的根文件夹' }
      }
    }
    return null
  }

  // CORS（便于任意端口前端调试）
  res.setHeader('Access-Control-Allow-Origin', '*')
  res.setHeader('Access-Control-Allow-Methods', 'GET,POST,PUT,DELETE,OPTIONS')
  res.setHeader('Access-Control-Allow-Headers', 'Content-Type')
  if (req.method === 'OPTIONS') {
    res.writeHead(204)
    return res.end()
  }

  // ---------- 契约自检报告（mock 专属，自己不参与校验；放在会话守卫之前，账号实例也要能用） ----------
  if (p === `${CONTRACT_BASE}/reset` && req.method === 'POST') {
    contractReportReset()
    return ok(res, { ok: true })
  }
  if (p === CONTRACT_BASE && req.method === 'GET') return ok(res, contractReportView())

  try {
    // ---------- 账号会话（设了 CIRRUS_MOCK_SESSION=account 才生效） ----------
    if (SESSION_MODE) {
      const deny = await accountDeny()
      if (deny) return bad(res, deny.status, deny.message, deny.code)
    }

    // ---------- auth ----------
    if (p === '/api/auth/status') {
      const session = sessionFor(req)
      if (session.kind === 'account') {
        // 账号会话不外泄 139 的信息（照 src/api/auth.rs::status）：account 与
        // token 到期时间一律 null，续期状态是主人凭据的事、恒 false
        return ok(res, {
          logged_in: loggedIn,
          account: null,
          token_expire_time: null,
          refresh_due: false,
          session,
        })
      }
      return ok(res, {
        logged_in: loggedIn,
        account: loggedIn ? account : null,
        // token 到期时间用毫秒时间戳（与真实后端的字节一致：cloud139 存的是毫秒，前端也按毫秒减 7 天算
        // 续期窗口）；样例 token 剩 20 天，离 7 天的续期阈值还远，所以 refresh_due 是 false（贴近真实后端的常态）
        token_expire_time: loggedIn ? now + 20 * 24 * 3600e3 : null,
        refresh_due: false,
        session,
      })
    }
    if (p === '/api/auth/login' && req.method === 'POST') {
      const body = await readJson()
      const token = String(body.token ?? '')
      if (!token.trim()) return bad(res, 400, 'token 不能为空')
      if (token.length < 10) return bad(res, 400, 'token 看起来无效（过短）')
      loggedIn = true
      // 照 src/api/auth.rs::login：回登录成功的 139 账号
      return ok(res, { ok: true, account })
    }
    if (p === '/api/auth/logout' && req.method === 'POST') {
      loggedIn = false
      return ok(res)
    }

    // ---------- files ----------
    if (p === '/api/files/list') {
      const path = q.get('path') || '/'
      const page = Math.max(1, Number(q.get('page') || 1))
      const pageSize = Math.max(1, Number(q.get('page_size') || 500))
      const result = listDir(path, page, pageSize)
      if (!result) return bad(res, 404, `目录不存在：${path}`)
      return ok(res, result)
    }
    if (p === '/api/files/mkdir' && req.method === 'POST') {
      const body = await readJson()
      const path = String(body.path ?? '').replace(/\/+$/, '') || '/'
      if (!path.startsWith('/')) return bad(res, 400, '路径必须以 / 开头')
      // mkdir_all 语义
      const segs = path.split('/').filter(Boolean)
      let acc = ''
      for (const s of segs) {
        acc += `/${s}`
        if (!dirs.has(acc)) addDir(acc, 0)
      }
      return ok(res)
    }
    if (p === '/api/files/rename' && req.method === 'POST') {
      const body = await readJson()
      const source = String(body.source ?? '')
      const targetName = String(body.target_name ?? '').trim()
      if (!targetName) return bad(res, 400, 'target_name 不能为空')
      const parentPath = parentOf(source)
      const parent = dirs.get(parentPath)
      const oldName = baseName(source)
      if (!parent || !parent.has(oldName)) return bad(res, 404, `源不存在：${source}`)
      if (parent.has(targetName) && targetName !== oldName) {
        if (!body.force) return bad(res, 409, `目标已存在：${targetName}`, 'conflict')
        parent.delete(targetName) // force：直接顶掉旧目标（mock 层面）
      }
      const item = parent.get(oldName)
      parent.delete(oldName)
      item.name = targetName
      parent.set(targetName, item)
      // 目录重命名：重key目录及其所有后代
      if (dirs.has(source)) {
        const newSource = parentPath === '/' ? `/${targetName}` : `${parentPath}/${targetName}`
        for (const [k, v] of [...dirs.entries()].filter(([k2]) => k2 === source || k2.startsWith(`${source}/`))) {
          dirs.delete(k)
          dirs.set(newSource + k.slice(source.length), v)
        }
      }
      return ok(res)
    }
    if ((p === '/api/files/move' || p === '/api/files/copy') && req.method === 'POST') {
      const body = await readJson()
      const sources = Array.isArray(body.sources) ? body.sources : []
      const targetDir = String(body.target_dir ?? '')
      if (!dirs.has(targetDir)) return bad(res, 404, `目标目录不存在：${targetDir}`)
      const targetParent = dirs.get(targetDir)
      const isCopy = p === '/api/files/copy'
      for (const src of sources) {
        const parent = dirs.get(parentOf(src))
        const name = baseName(src)
        const item = parent?.get(name)
        if (!item) return bad(res, 404, `源不存在：${src}`)
        if (targetDir === src || targetDir.startsWith(`${src === '/' ? '' : src}/`)) {
          return bad(res, 400, '不能移动/复制到自身或其子目录')
        }
        const existing = targetParent.get(name)
        if (existing) {
          if (isCopy) {
            const identical =
              existing.kind === 'file' && item.kind === 'file' && existing.content_hash === item.content_hash
            if (body.allow_file_conflict !== true && !identical) {
              return bad(res, 409, `目标已存在同名：${name}`, 'conflict')
            }
          } else if (existing.kind === 'file' && item.kind === 'file') {
            return bad(res, 409, `目标已存在同名：${name}`, 'conflict')
          }
        }
        targetParent.set(name, isCopy ? { ...item, name } : item)
        if (dirs.has(src)) {
          const dst = targetDir === '/' ? `/${name}` : `${targetDir}/${name}`
          dirs.set(dst, dirs.get(src))
          if (!isCopy) dirs.delete(src)
        }
        if (!isCopy) parent.delete(name)
      }
      return ok(res)
    }
    if (p === '/api/files/delete' && req.method === 'POST') {
      const body = await readJson()
      const path = String(body.path ?? '')
      if (dirs.has(path)) {
        if (!body.recursive) return bad(res, 400, '目录需 recursive')
        dirs.delete(path)
      }
      const parent = dirs.get(parentOf(path))
      if (!parent?.has(baseName(path))) return bad(res, 404, `不存在：${path}`)
      parent.delete(baseName(path))
      return ok(res)
    }

    // ---------- 单文件直链下载 ----------
    // 照后端新语义：返回对象存储的预签名直链 {url}，前端让浏览器直连（mock 用同 origin 的小文件顶替）
    if (p === '/api/files/download' && req.method === 'GET') {
      const path = q.get('path') || ''
      if (!path || path === '/') return bad(res, 400, 'path 不能为空或根目录')
      if (!exists(path)) return bad(res, 404, '云端条目不存在')
      if (dirs.has(path)) return bad(res, 400, '目录请用 /api/downloads 打包下载')
      return ok(res, { url: `/mock-download/${encodeURIComponent(baseName(path) || 'download.bin')}` })
    }
    // 直链指向的小文件：小体积字节 + attachment，文件名带回原名字（中文走 RFC 5987）
    if (p.startsWith('/mock-download/') && req.method === 'GET') {
      let name = 'download.bin'
      try {
        name = decodeURIComponent(p.slice('/mock-download/'.length)) || name
      } catch {
        /* 保持缺省名 */
      }
      res.writeHead(200, {
        'Content-Type': 'application/octet-stream',
        'Content-Disposition': `attachment; filename="download.bin"; filename*=UTF-8''${encodeURIComponent(name)}`,
      })
      return res.end(Buffer.from(`Cirrus mock 直链下载内容：${name}\n`))
    }

    // ---------- downloads ----------
    if (p === '/api/downloads' && req.method === 'POST') {
      const body = await readJson()
      const remotePath = String(body.remote_path ?? '')
      if (!exists(remotePath)) return bad(res, 404, `不存在：${remotePath}`)
      // target = 云端路径（浏览器保存的目录下发，见 TransferView.target 的注释）
      const task = makeTask(baseName(remotePath), 20 * 1024 * 1024, 'download', remotePath)
      return ok(res, { task_id: task.id })
    }
    if (p.startsWith('/api/downloads/') && req.method === 'GET') {
      const id = decodeURIComponent(p.slice('/api/downloads/'.length))
      res.writeHead(200, {
        'Content-Type': 'application/octet-stream',
        'Content-Disposition': `attachment; filename="mock-download.txt"`,
      })
      return res.end(`Cirrus mock download content for task ${id}\n`)
    }
    if (p === '/api/downloads/cancel' && req.method === 'POST') return ok(res)

    // ---------- transfers ----------
    if (p === '/api/transfers') {
      // 与真实后端一致：按创建时间升序的快照数组；账号会话只看得到自己发起的任务
      const list = [...transfers.values()].filter((t) => !SESSION_MODE || t.owner === 'account')
      return ok(res, list.map(transferView))
    }
    if (p === '/api/transfers/cancel' && req.method === 'POST') {
      // 照 src/api/transfers.rs::cancel：运行中的任务取消、已结束的从列表移除
      const body = await readJson()
      const id = String(body.id ?? '')
      const t = transfers.get(id)
      if (!t) return bad(res, 404, '任务不存在')
      if (t.status === 'pending' || t.status === 'running') {
        if (t.timer) clearInterval(t.timer) // 停掉演示进度的定时器，别让它把任务又推到 finished
        t.status = 'cancelled'
        emitTask(t)
        return ok(res, { ok: true, status: 'cancelled' })
      }
      transfers.delete(id)
      return ok(res, { ok: true, status: 'removed' })
    }

    // ---------- events (SSE) ----------
    if (p === '/api/events') {
      res.writeHead(200, {
        'Content-Type': 'text/event-stream',
        'Cache-Control': 'no-cache',
        Connection: 'keep-alive',
      })
      res.write(`: connected\n\n`)
      sseClients.add(res)
      const hb = setInterval(() => res.write(`: ping\n\n`), 15000)
      // 必须挂 res 的 close 不是 req 的：Node 下 GET 请求一完成 req 的 close 就触发
      //（连接还没断），挂 req 会把刚建立的连接立刻移出广播名单、事件永远推不出去；
      // res 的 close 才在连接真的断开时触发
      res.on('close', () => {
        clearInterval(hb)
        sseClients.delete(res)
      })
      return
    }

    // ---------- upload ----------
    if (p === '/api/upload/begin' && req.method === 'POST') {
      // 上传登记：预检不模拟（不跳过、不冲突），只建任务；数据请求带 ?task= 时沿用同一个任务。
      // 清单条目可带 sha256（浏览器流式算好的文件哈希，后端据此直接流传 / 秒传）：mock 不校验哈希
      const body = await readJson()
      const files = (Array.isArray(body.files) ? body.files : []).filter((f) => typeof f?.name === 'string')
      if (!files.length) return bad(res, 400, '清单里没有文件')
      const name = files.length === 1 ? baseName(files[0].name) : `上传 ${files.length} 个文件`
      const total = files.reduce((s, f) => s + (Number(f.size) || 0), 0)
      // target = 云端目标目录（清单的落点）
      const task = makeTask(name, total, 'upload', String(body.path ?? '').trim() || '/')
      task.status = 'pending'
      return ok(res, { task_id: task.id, name, skip: [] })
    }
    if (p === '/api/upload' && req.method === 'POST') {
      const body = await readBody()
      // 粗略解析 multipart 中的 filename 只为取任务名；与真实后端一致：每个请求一个任务
      const text = body.toString('latin1')
      const names = [...text.matchAll(/filename="([^"]+)"/g)].map((m) => m[1])
      if (!names.length) return bad(res, 400, '未找到文件字段')
      // 登记过的任务（?task=）：数据是流给它的，不再另建
      const bound = q.get('task')
      if (bound && transfers.has(bound)) {
        transfers.get(bound).status = 'running'
        return ok(res, { task_id: bound })
      }
      // 未登记的旧形态请求：multipart 里的 path 字段就是云端目标目录（拿不到按根）
      const utf8 = body.toString('utf8')
      const field = utf8.match(/name="path"\r?\n\r?\n([\s\S]*?)\r?\n--/)
      const target = field ? field[1].trim() || '/' : '/'
      const name = names.length === 1 ? decodeURIComponent(names[0]) : `上传 ${names.length} 个文件`
      const task = makeTask(name, 15 * 1024 * 1024, 'upload', target)
      return ok(res, { task_id: task.id })
    }
    if (p === '/api/upload/local' && req.method === 'POST') {
      const body = await readJson()
      const localPath = String(body.local_path ?? '')
      if (!localPath.trim()) return bad(res, 400, 'local_path 不能为空')
      // target = 云端目标目录（LocalUploadRequest.remote_dir）
      const task = makeTask(
        localPath.split(/[\\/]/).pop() || 'local.bin',
        12 * 1024 * 1024,
        'upload',
        String(body.remote_dir ?? '').trim() || '/'
      )
      return ok(res, { task_id: task.id })
    }

    // ---------- sync ----------
    // 计划照后端是一次性的：plan 时登记名字与位置说明（「源 → 目的地」，api/sync.rs），
    // execute 按它建任务并移除
    if (p === '/api/sync/plan' && req.method === 'POST') {
      const body = await readJson()
      const upload = body.source?.type === 'local'
      const srcPath = String(body.source?.path ?? '').trim()
      const dstPath = String(body.dest?.path ?? '').trim()
      const actions = [
        { action: upload ? 'upload' : 'download', path: '工作计划.txt', size: 18 * 1024, change: 'new' },
        { action: upload ? 'upload' : 'download', path: '风景.jpg', size: 4 * 1024 * 1024, change: 'changed' },
        { action: 'skip', path: '无损.flac' },
        ...(body.options?.delete ? [{ action: 'delete', path: '过期数据/', target: upload ? 'cloud' : 'local' }] : []),
      ]
      const planId = `plan-${++taskSeq}`
      syncPlans.set(planId, { name: `同步 ${srcPath} → ${dstPath}`, target: `${srcPath} → ${dstPath}` })
      return ok(res, { plan_id: planId, actions })
    }
    if (p === '/api/sync/execute' && req.method === 'POST') {
      const body = await readJson()
      const planId = String(body.plan_id ?? '')
      if (!planId) return bad(res, 400, 'plan_id 不能为空')
      const stored = syncPlans.get(planId)
      if (!stored) return bad(res, 404, '计划不存在或已执行')
      syncPlans.delete(planId) // 计划一次性：执行即移除（照后端）
      // 进度走 kind=sync 的 SSE 事件（makeTask 自己推，终态 finished）
      const task = makeTask(stored.name, 6 * 1024 * 1024, 'sync', stored.target)
      return ok(res, { task_id: task.id })
    }

    // ---------- system / media ----------
    if (p === '/api/system/info') {
      return ok(res, {
        name: 'Cirrus',
        version: '0.1.0-mock',
        port: PORT,
        base_url: `http://127.0.0.1:${PORT}`,
        config_dir: CONFIG_DATA,
        cache_dir: join(LOCAL_DATA, 'cache'),
        logged_in: loggedIn,
        account: loggedIn ? account : null,
        enable_thumbs: true,
        tray: process.platform === 'win32',
        app_installed: false,
        log_path: join(LOCAL_DATA, 'logs', 'cirrus.log'),
      })
    }
    if (p === '/api/system/clear-cache' && req.method === 'POST') return ok(res)
    if (p === '/api/system/settings' && req.method === 'GET') return ok(res, appSettings)
    if (p === '/api/system/settings' && req.method === 'POST') {
      const body = await readJson()
      appSettings.auto_open = Boolean(body.auto_open)
      appSettings.autostart = Boolean(body.autostart)
      return ok(res, { ...appSettings })
    }
    if (p === '/api/system/open' && req.method === 'POST') return ok(res, { ok: true, mode: 'browser' })
    if (p === '/api/system/quit' && req.method === 'POST') return ok(res, { ok: true })

    // ---------- 本机选择器 / 下载到本机（mock 没有桌面，一律当作取消） ----------
    if (p === '/api/dialog/pick' && req.method === 'POST') return ok(res, { paths: [] })
    if (p === '/api/downloads/local' && req.method === 'POST') {
      const body = await readJson()
      const first = String(body.paths?.[0] ?? '')
      // target = 本机目标目录（落盘下载，见 TransferView.target 的注释）
      const task = makeTask(
        baseName(first) || 'download',
        8 * 1024 * 1024,
        'download',
        String(body.local_dir ?? '').trim()
      )
      return ok(res, { task_id: task.id })
    }

    // ---------- 图片时间线 ----------
    if (p === '/api/gallery') {
      // 账号会话忽略传入的 path，恒用它的根文件夹；其余照旧
      const root = SESSION_MODE ? SESSION_ROOT : q.get('path') || '/'
      const mediaOf = (name) =>
        /\.(mp4|mov|mkv|webm)$/i.test(name)
          ? 'video'
          : /\.(jpe?g|png|gif|webp|heic|bmp|avif)$/i.test(name)
            ? 'image'
            : null
      const items = []
      for (const [dir, list] of dirs) {
        if (root !== '/' && dir !== root && !dir.startsWith(root === '/' ? '/' : `${root}/`)) continue
        for (const it of list.values()) {
          if (it.kind === 'dir') continue
          const media = mediaOf(it.name)
          if (media)
            items.push({
              path: `${dir === '/' ? '' : dir}/${it.name}`,
              parent: dir,
              name: it.name,
              size: it.size,
              modified: it.modified,
              media,
            })
        }
      }
      items.sort((a, b) => String(b.modified).localeCompare(String(a.modified)))
      return ok(res, { items, dirs: dirs.size, truncated: false })
    }

    // ---------- 同步任务（内存态，重启即清空） ----------
    if (p === '/api/sync/tasks' && req.method === 'GET') return ok(res, { tasks: syncTasks.map(syncTaskView) })
    {
      const match = p.match(/^\/api\/sync\/tasks\/([^/]+)\/runs$/)
      if (match && req.method === 'GET') {
        const task = syncTasks.find((t) => t.id === decodeURIComponent(match[1]))
        if (!task) return bad(res, 404, '任务不存在')
        return ok(res, { runs: syncRunsFor(task) })
      }
    }
    if (p === '/api/sync/tasks' && req.method === 'POST') {
      const body = normalizeTask(await readJson())
      if (body.error) return bad(res, 400, body.error)
      const task = { ...body, id: `st-${++taskSeq}`, created_at: new Date().toISOString() }
      syncTasks.push(task)
      return ok(res, { task: syncTaskView(task) })
    }
    if (p === '/api/sync/tasks/update' && req.method === 'POST') {
      const raw = await readJson()
      const task = syncTasks.find((t) => t.id === String(raw.id ?? ''))
      if (!task) return bad(res, 404, '任务不存在')
      const body = normalizeTask(raw)
      if (body.error) return bad(res, 400, body.error)
      Object.assign(task, body)
      return ok(res, { task: syncTaskView(task) })
    }
    if (p === '/api/sync/tasks/delete' && req.method === 'POST') {
      const raw = await readJson()
      const task = syncTasks.find((t) => t.id === String(raw.id ?? ''))
      if (!task) return bad(res, 404, '任务不存在')
      syncTasks.splice(syncTasks.indexOf(task), 1)
      syncRuns.delete(task.id)
      return ok(res)
    }
    if (p === '/api/sync/tasks/run' && req.method === 'POST') {
      const raw = await readJson()
      const task = syncTasks.find((t) => t.id === String(raw.id ?? ''))
      if (!task) return bad(res, 404, '任务不存在')
      const t = makeTask(task.name || '同步', 6 * 1024 * 1024, 'sync', syncTargetText(task))
      return ok(res, { task_id: t.id })
    }
    if (p === '/api/sync/tasks/preview' && req.method === 'POST') {
      const raw = await readJson()
      const task = syncTasks.find((t) => t.id === String(raw.id ?? ''))
      if (!task) return bad(res, 404, '任务不存在')
      const actionName = task.direction === 'upload' ? 'upload' : 'download'
      return ok(res, {
        plan_id: `plan-${++taskSeq}`,
        actions: [
          { action: actionName, path: '相册/风景.jpg', size: 4 * 1024 * 1024, change: 'new' },
          { action: actionName, path: '文档/计划.txt', size: 18 * 1024, change: 'changed' },
          { action: 'skip', path: '音乐/无损.flac' },
          ...(task.delete
            ? [{ action: 'delete', path: '过期/', target: task.direction === 'upload' ? 'cloud' : 'local' }]
            : []),
        ],
      })
    }
    if (p === '/api/sync/tasks/execute' && req.method === 'POST') {
      const raw = await readJson()
      const task = syncTasks.find((t) => t.id === String(raw.id ?? ''))
      if (!task) return bad(res, 404, '任务不存在')
      const t = makeTask(task.name || '同步', 6 * 1024 * 1024, 'sync', syncTargetText(task))
      return ok(res, { task_id: t.id })
    }

    // ---------- 回收站 ----------
    if (p === '/api/recycle' && req.method === 'GET') {
      const cursor = Math.max(0, Number(q.get('cursor')) || 0)
      const limit = Number(q.get('limit')) || 100
      if (limit < 1 || limit > 100) return bad(res, 400, 'limit 必须在 1~100 之间')
      const items = recycleItems.slice(cursor, cursor + limit)
      const next = cursor + items.length < recycleItems.length ? String(cursor + items.length) : null
      return ok(res, { items, next_cursor: next })
    }
    if (p === '/api/recycle/restore' && req.method === 'POST') {
      const body = await readJson()
      const ids = Array.isArray(body.ids) ? body.ids.map(String) : []
      if (!ids.length || ids.length > 100) return bad(res, 400, 'ids 必须为 1~100 个')
      removeRecycleByIds(ids)
      return ok(res, { ok: true, task_id: null })
    }
    if (p === '/api/recycle/delete' && req.method === 'POST') {
      const body = await readJson()
      const ids = Array.isArray(body.ids) ? body.ids.map(String) : []
      if (!ids.length || ids.length > 100) return bad(res, 400, 'ids 必须为 1~100 个')
      removeRecycleByIds(ids)
      return ok(res, { ok: true, task_id: null })
    }

    // ---------- webdav ----------
    // 设置接口只剩 enabled；开启的前提是至少一个账号带任何权限（四级统一后凡有任一权限都能登 WebDAV）
    if (p === '/api/system/webdav' && req.method === 'GET') return ok(res, webdavStatus())
    if (p === '/api/system/webdav' && req.method === 'POST') {
      const body = await readJson()
      const enabled = Boolean(body.enabled)
      if (enabled && !hasDavAccount()) return bad(res, 400, '开启服务需要先添加 WebDAV 账号')
      webdav.enabled = enabled
      return ok(res, webdavStatus())
    }
    // ---------- 账号（校验规则照 src/api/accounts.rs 的账号接口抄） ----------
    if (p === '/api/system/accounts' && req.method === 'GET') {
      return ok(res, { accounts: accounts.map(accountView) })
    }
    if (p === '/api/system/accounts' && req.method === 'POST') {
      if (accounts.length >= MAX_ACCOUNTS) return bad(res, 400, `账号最多 ${MAX_ACCOUNTS} 个`)
      const body = await readJson()
      if (!String(body.password ?? '')) return bad(res, 400, '密码不能为空')
      const v = validateUserName(body.name, null)
      if (v.error) return bad(res, 400, v.error)
      const r = normalizeRoot(body.root ?? '/')
      if (r.error) return bad(res, 400, r.error)
      const perms = normalizePermissions(body.permissions ?? ['read'])
      if (perms.error) return bad(res, 400, perms.error)
      const made = {
        id: freshAccountId(),
        name: v.name,
        password_set: true,
        root: r.root,
        permissions: perms.permissions,
      }
      accounts.push(made)
      return ok(res, accountView(made))
    }
    if (p === '/api/system/accounts/update' && req.method === 'POST') {
      const body = await readJson()
      const made = accounts.find((a) => a.id === String(body.id ?? ''))
      if (!made) return bad(res, 404, '账号不存在')
      let name = made.name
      if (body.name !== undefined && body.name !== null) {
        const v = validateUserName(body.name, made.id)
        if (v.error) return bad(res, 400, v.error)
        name = v.name
      }
      let root = made.root
      if (body.root !== undefined && body.root !== null) {
        const r = normalizeRoot(body.root)
        if (r.error) return bad(res, 400, r.error)
        root = r.root
      }
      let permissions = made.permissions
      if (body.permissions !== undefined && body.permissions !== null) {
        const perms = normalizePermissions(body.permissions)
        if (perms.error) return bad(res, 400, perms.error)
        // 服务开启时，改完之后仍要至少一个 WebDAV 账号
        if (
          webdav.enabled &&
          !perms.permissions.includes('read') &&
          !accounts.some((a) => a.id !== made.id && a.permissions.includes('read'))
        ) {
          return bad(res, 400, 'WebDAV 开启时至少保留一个 WebDAV 账号')
        }
        permissions = perms.permissions
      }
      made.name = name
      made.root = root
      made.permissions = permissions
      // 省略 / 空串 = 不改密码
      if (typeof body.password === 'string' && body.password) made.password_set = true
      return ok(res, accountView(made))
    }
    if (p === '/api/system/accounts/delete' && req.method === 'POST') {
      const body = await readJson()
      const made = accounts.find((a) => a.id === String(body.id ?? ''))
      if (!made) return bad(res, 404, '账号不存在')
      // 服务开启时至少保留一个 WebDAV 账号；没开时允许删到 0 个
      if (
        webdav.enabled &&
        made.permissions.includes('read') &&
        !accounts.some((a) => a.id !== made.id && a.permissions.includes('read'))
      ) {
        return bad(res, 400, 'WebDAV 开启时至少保留一个 WebDAV 账号')
      }
      accounts.splice(accounts.indexOf(made), 1)
      return ok(res, { ok: true })
    }
    // ---------- 远程访问（校验失败时不改动内存状态） ----------
    if (p === '/api/system/remote' && req.method === 'GET') return ok(res, remoteStatus())
    if (p === '/api/system/remote' && req.method === 'POST') {
      const body = await readJson()
      if (!Array.isArray(body.allowed_ips)) return bad(res, 400, '白名单 IP 无效')
      if (body.allowed_ips.length > 64) return bad(res, 400, '白名单 IP 最多 64 项')
      const ips = body.allowed_ips
        .map(String)
        .map((s) => s.trim())
        .filter(Boolean)
      for (const it of ips) if (!validIpOrCidr(it)) return bad(res, 400, `白名单 IP 含无效项：${it}`)
      if (!Array.isArray(body.allowed_hosts)) return bad(res, 400, '白名单域名无效')
      if (body.allowed_hosts.length > 64) return bad(res, 400, '白名单域名最多 64 项')
      const hosts = body.allowed_hosts
        .map(String)
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean)
      for (const it of hosts) if (!validHost(it)) return bad(res, 400, `白名单域名含无效项：${it}`)
      const enabled = Boolean(body.enabled)
      const hasPassword = remote.password_set || (typeof body.password === 'string' && body.password !== '')
      if (enabled && !hasPassword) return bad(res, 400, '允许远程连接需要先设置密码')
      if (enabled && !ips.length && !hosts.length) {
        return bad(res, 400, '允许远程连接需要至少一项 IP 或域名白名单，否则所有连接都会被重置')
      }
      remote.enabled = enabled
      remote.allowed_ips = ips
      remote.allowed_hosts = hosts
      if (typeof body.password === 'string' && body.password) remote.password_set = true
      return ok(res, remoteStatus())
    }
    // ---------- 缩略图 / 预览 ----------
    // 缩略图：按 path 哈希色相的 SVG 占位（预览接口行为保持不变）
    if (p === '/api/thumb') {
      const path = q.get('path') || ''
      res.writeHead(200, { 'Content-Type': 'image/svg+xml; charset=utf-8' })
      return res.end(thumbSvg(path))
    }
    if (p === '/api/preview') {
      const path = q.get('path') || ''
      const isText = /\.(txt|md|csv)$/i.test(path)
      if (isText) {
        res.writeHead(200, { 'Content-Type': 'text/plain; charset=utf-8' })
        return res.end(`Cirrus mock 预览内容：${path}\n这是一个用于验证文本预览的示例文件。\n`.repeat(8))
      }
      res.writeHead(200, { 'Content-Type': 'image/png' })
      return res.end(tinyPng(103, 101, 198))
    }

    bad(res, 404, `mock 未实现：${req.method} ${p}`)
  } catch (err) {
    bad(res, 500, `mock 内部错误：${err?.message ?? err}`)
  }
})

// 监听出错必须接住：否则 Node 带着未捕获的异常退出，在后台 / 脚本里什么都看不见（出过：冒烟的三个
// mock 里有一个就这样没了）。本机的 TCP 动态端口范围是 1024–15000，项目的 139xx 全在里面，起不来是
// 偶发的事：别的程序的出站连接正占着这个端口时报 EADDRINUSE；系统临时保留的端口段（Hyper-V / WSL
// 一类会成段划走，netsh int ipv4 show excludedportrange protocol=tcp 可查）报 EACCES。都是稍后重试或换端口
server.on('error', (err) => {
  if (err.code === 'EADDRINUSE' || err.code === 'EACCES') {
    console.error(
      `[mock] 端口 ${PORT} 监听不了（${err.code}）：被别的程序占着，或在系统保留的端口段里。稍后重试，或用 CIRRUS_MOCK_PORT 换一个端口。`
    )
  } else {
    console.error(`[mock] 监听失败：${err.message}`)
  }
  process.exit(1)
})
server.listen(PORT, '127.0.0.1', () => {
  console.log(`[mock] Cirrus mock API listening on http://127.0.0.1:${PORT}`)
})
