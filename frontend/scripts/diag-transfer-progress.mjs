// 一次性端到端：传输进度是否单调——三条「每个文件开工时才登记总量」的链路，改完预登记额度后跑：
//   ① multipart 上传（旧形态：一次请求整批落盘再传，POST /api/upload 不带 task）
//   ② 本机目录上传（POST /api/upload/local，库自己递归整棵目录）
//   ③ 多选「下载到…」（POST /api/downloads/local，条目之间）
// 逐个登记时每传完一个文件「已传」都恰好追平「总量」，进度条反复跳到 100% 再回落；
// 现在整批的大小开工前就登记，总量从头到尾不变、百分比单调不减。
// ① 顺带锁定「目录拖拽上传时不同子目录的同名文件不互相覆盖」（临时落盘路径曾经撞车）。
// ④ 浏览器上传的新形态（先 POST /api/upload/begin 登记，再 POST /api/upload?task= 流式发数据）：
//    服务器边收边传——盯着它暂存目录的峰值，任何时刻不超过暂存额度；发到一半断开后再拖入
//    同一批，已传的被跳过、只传剩下的；同名不同大小的冲突；登记后不发数据的任务到点作废。
//    改 api/upload.rs 的 begin / stream / Staging 后跑。
// 写操作只落在 /cirrus-test/cirrus-transfer-<时间戳>/（自建目录，样本是自己造的随机字节；
// ①~③ 约 1.5 MiB，④ 约 100 MiB）；③ 对云端只读、落到本机临时目录。结束删自建目录，并把自己的
// 回收站条目按「id + 完整名字」彻底删除。绝不清空回收站、不做模糊批删。
// 前置：调试服务运行在 13900 且已登录，且与本脚本在同一台机器上（④ 要看它的缓存目录）。
import { randomBytes } from 'node:crypto'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const TS = Date.now().toString(36)
const TMP = `/cirrus-test/cirrus-transfer-${TS}`
const TMP_BASE = TMP.slice(TMP.lastIndexOf('/') + 1)
const MP_DIR = `${TMP}/multipart`
const LOCAL_DIR = `${TMP}/local`
const SRC_NAME = `cirrus-src-${TS}`
const SAME = '同 名.bin'
/** 甲 / 乙 两个子目录各放一个同名文件，内容不同（长度与首字节都可辨认）。 */
const SAME_A = Buffer.alloc(30_000, 1)
const SAME_B = Buffer.alloc(29_000, 2)
const TERMINAL = ['finished', 'failed', 'cancelled']
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
/** 8~50 KiB 的随机内容（不可压缩、不会撞上云端秒传）。 */
const sample = () => randomBytes(8 * 1024 + Math.floor(Math.random() * 42 * 1024))
const MIB = 1024 * 1024
/** 后端的暂存额度（crates/cirrus/src/api/upload.rs 的 STAGING_BUDGET）：④ 的暂存峰值按它判。 */
const STAGING_BUDGET = 64 * MIB
/** 调试服务的缓存目录（state.rs：默认 %LOCALAPPDATA%\cirrus，可用 CIRRUS_CACHE_DIR 覆盖）。 */
const CACHE_DIR = process.env.CIRRUS_CACHE_DIR ?? join(process.env.LOCALAPPDATA ?? '', 'cirrus')

const results = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}
const api = async (method, path, body) => {
  const multipart = body instanceof FormData
  const res = await fetch(API + path, {
    method,
    headers: body === undefined || multipart ? {} : { 'Content-Type': 'application/json' },
    // multipart 的 Content-Type（含 boundary）交给运行时填。
    body: body === undefined ? undefined : multipart ? body : JSON.stringify(body),
    signal: AbortSignal.timeout(180_000),
  })
  let json = null
  try {
    json = await res.json()
  } catch {
    /* 非 JSON */
  }
  return { status: res.status, json }
}
const list = async (dir) => {
  const r = await api('GET', `/api/files/list?path=${encodeURIComponent(dir)}&page=1&page_size=500`)
  return r.json?.items ?? []
}

/** 按游标翻完整个回收站，返回名字精确等于 name 的条目（找不到返回 null） */
const findInRecycle = async (name) => {
  let cursor = null
  for (let i = 0; i < 20; i++) {
    const q = cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''
    const r = await api('GET', `/api/recycle?limit=100${q}`)
    if (r.status !== 200) throw new Error(`GET /api/recycle 失败：${r.status}`)
    const hit = (r.json?.items ?? []).find((x) => x.name === name)
    if (hit) return hit
    cursor = r.json?.next_cursor
    if (!cursor) return null
  }
  return null
}
/** 云端回收站可能滞后：轮询直到出现（超时返回 null） */
const waitInRecycle = async (name, timeoutMs = 60_000) => {
  const t0 = Date.now()
  while (Date.now() - t0 < timeoutMs) {
    const hit = await findInRecycle(name)
    if (hit) return hit
    await sleep(2000)
  }
  return null
}

// ---------- SSE：收下全部任务快照，事后按任务 id 过滤 ----------
const abort = new AbortController()
const events = []
const sse = fetch(`${API}/api/events`, { signal: abort.signal }).then(async (res) => {
  const decoder = new TextDecoder()
  let buffer = ''
  try {
    for await (const chunk of res.body) {
      buffer += decoder.decode(chunk, { stream: true })
      let end
      while ((end = buffer.indexOf('\n\n')) !== -1) {
        const frame = buffer.slice(0, end)
        buffer = buffer.slice(end + 2)
        for (const line of frame.split('\n')) {
          if (!line.startsWith('data:')) continue
          try {
            const e = JSON.parse(line.slice(5).trim())
            if (e.id) events.push({ at: Date.now(), ...e })
          } catch {
            /* 心跳 / 非 JSON */
          }
        }
      }
    }
  } catch {
    /* 我们自己中止的 */
  }
})

/** 等任务到终态；返回它的快照序列（连续相同的只留一条）与终态快照。 */
const waitTask = async (taskId, timeoutMs = 300_000) => {
  const t0 = Date.now()
  let last
  while (Date.now() - t0 < timeoutMs) {
    last = events.find((e) => e.id === taskId && TERMINAL.includes(e.status))
    if (last) break
    await sleep(150)
  }
  const seen = new Set()
  const rows = events
    .filter((e) => e.id === taskId)
    .filter((e) => {
      const key = `${e.processed}|${e.total}|${e.status}`
      return seen.has(key) ? false : seen.add(key)
    })
  return { rows, last, t0: rows[0]?.at ?? Date.now() }
}

/** 打印快照序列（多了就等距抽稀）。 */
const printRows = (rows, t0) => {
  const step = Math.max(1, Math.ceil(rows.length / 24))
  console.log('     时刻   已传(KiB)  总量(KiB)   进度  状态')
  rows.forEach((e, i) => {
    if (i % step !== 0 && i !== rows.length - 1) return
    const pct = e.total > 0 ? `${((e.processed / e.total) * 100).toFixed(1).padStart(5)}%` : '    — '
    console.log(
      `   ${String(e.at - t0).padStart(6)}ms  ${(e.processed / 1024).toFixed(0).padStart(9)}  ${(e.total / 1024).toFixed(0).padStart(9)}  ${pct}  ${e.status}`
    )
  })
}

/** 进度单调的四项断言；`expectTotal` 给出时还核对总量。 */
const checkMonotonic = (label, { rows, last }, expectTotal) => {
  const live = rows.filter((e) => !TERMINAL.includes(e.status))
  const withBytes = live.filter((e) => e.total > 0)
  // 「回落」= 到过 100% 之后又低于 100%。
  let reachedFull = false
  let bounces = 0
  live.forEach((e) => {
    if (e.total > 0 && reachedFull && e.processed < e.total) bounces++
    if (e.total > 0 && e.processed >= e.total) reachedFull = true
  })
  const pct = (e) => (e.total > 0 ? e.processed / e.total : 0)
  check(
    `${label}：任务成功`,
    last?.status === 'finished',
    `${last?.status ?? '超时'}${last?.error ? ' ' + last.error : ''}${last?.note ? ' ' + last.note : ''}`
  )
  check(
    `${label}：总量从第一个带字节的事件起就不变`,
    withBytes.length > 0 && withBytes.every((e) => e.total === withBytes[0].total),
    withBytes.length ? `首个 ${withBytes[0].total} / 最终 ${last?.total}` : '没有带字节数的进行中事件'
  )
  if (expectTotal !== undefined) {
    check(`${label}：总量 = 整批样本的字节数`, last?.total === expectTotal, `${last?.total} / ${expectTotal}`)
  }
  check(`${label}：进度到过 100% 后没有回落`, bounces === 0, `回落 ${bounces} 次`)
  check(
    `${label}：百分比单调不减`,
    withBytes.every((e, i) => i === 0 || pct(e) >= pct(withBytes[i - 1]) - 1e-9)
  )
  check(
    `${label}：已传字节单调不减`,
    live.every((e, i) => i === 0 || e.processed >= live[i - 1].processed)
  )
  check(
    `${label}：收尾时已传 = 总量`,
    last?.status === 'finished' && last.processed === last.total,
    `${last?.processed} / ${last?.total}`
  )
}

/** 取一个云端文件的全部字节（经对象存储直链，不经过本服务）。 */
const cloudBytes = async (path) => {
  const r = await api('GET', `/api/files/download?path=${encodeURIComponent(path)}`)
  if (r.status !== 200 || !r.json?.url) throw new Error(`取直链失败：${r.status} ${r.json?.message ?? ''}`)
  const res = await fetch(r.json.url, { signal: AbortSignal.timeout(60_000) })
  if (!res.ok) throw new Error(`直链 ${res.status}`)
  return Buffer.from(await res.arrayBuffer())
}

// ---------- ④ 流式上传的辅助 ----------

/** 一个任务到目前为止的最后一帧快照（SSE 事件流里） */
const latest = (taskId) => events.filter((e) => e.id === taskId).at(-1)

/** 上传登记（照前端 beginUpload）：交清单，回 `{ task_id, name, skip }` */
const begin = (dir, files, force = false) =>
  api('POST', '/api/upload/begin', {
    path: dir,
    force,
    files: files.map((f) => ({ name: f.name, size: f.data.length })),
  })

/** 目录下所有文件的大小之和（目录不在 = 0） */
function dirBytes(path) {
  let total = 0
  const walk = (p) => {
    for (const name of readdirSync(p)) {
      const full = join(p, name)
      if (statSync(full).isDirectory()) walk(full)
      else total += statSync(full).size
    }
  }
  try {
    walk(path)
  } catch {
    /* 目录还没建 / 已清掉 */
  }
  return total
}

/**
 * 流式发数据（照前端 uploadMultipart：path / force 文本字段 + 文件字段，relPath 作 filename）。
 * 每发完一个文件停一下再发下一个，让服务器来得及落盘；服务器暂存额度用完时会停止读
 * 请求体，这里的 yield 自然被背压卡住。`abortAt` 给出时，累计发出那么多字节后掐断请求
 * （模拟浏览器断网 / 关机）。
 */
async function streamData(dir, files, taskId, { abortAt = Infinity } = {}) {
  const controller = new AbortController()
  const encoder = new TextEncoder()
  const boundary = `----cirrusdiag${TS}`
  let sent = 0
  async function* parts() {
    yield encoder.encode(
      `--${boundary}\r\nContent-Disposition: form-data; name="path"\r\n\r\n${dir}\r\n` +
        `--${boundary}\r\nContent-Disposition: form-data; name="force"\r\n\r\nfalse\r\n`
    )
    for (const f of files) {
      yield encoder.encode(
        `--${boundary}\r\nContent-Disposition: form-data; name="files"; filename="${f.name}"\r\n` +
          'Content-Type: application/octet-stream\r\n\r\n'
      )
      yield f.data
      yield encoder.encode('\r\n')
      sent += f.data.length
      if (sent >= abortAt) {
        controller.abort()
        return
      }
      await sleep(250)
    }
    yield encoder.encode(`--${boundary}--\r\n`)
  }
  let res
  try {
    res = await fetch(`${API}/api/upload?task=${encodeURIComponent(taskId)}`, {
      method: 'POST',
      headers: { 'Content-Type': `multipart/form-data; boundary=${boundary}` },
      body: ReadableStream.from(parts()),
      duplex: 'half',
      signal: controller.signal,
    })
  } catch {
    return { status: 0, aborted: controller.signal.aborted, sent, json: null }
  }
  let json = null
  try {
    json = await res.json()
  } catch {
    /* 非 JSON */
  }
  return { status: res.status, aborted: false, sent, json }
}

let created = false
let localTarget = null
try {
  const info = await api('GET', '/api/system/info')
  if (info.status !== 200 || info.json?.logged_in !== true) {
    console.error(`前置不满足：/api/system/info → ${info.status}，未登录或服务不在线`)
    process.exit(2)
  }
  await sleep(600)

  // ---------- 准备：专用测试目录（没有就建，已存在时后端回 409、忽略）+ 自建的临时目录 ----------
  await api('POST', '/api/files/mkdir', { path: '/cirrus-test' })
  const mk = await api('POST', '/api/files/mkdir', { path: TMP })
  check('创建云端临时目录', mk.status === 200, `${mk.status} ${mk.json?.message ?? ''}`)
  created = mk.status === 200

  // ---------- ① multipart 上传一批 ----------
  console.log(`\n[① multipart 上传：${MP_DIR}]`)
  const top = Array.from({ length: 30 }, (_, i) => ({ name: `f${i}.bin`, data: sample() }))
  const extras = ['e1.bin', 'e2.bin', 'e3.bin'].map((name) => ({ name: `乙/${name}`, data: sample() }))
  const batch = [...top, { name: `甲/${SAME}`, data: SAME_A }, { name: `乙/${SAME}`, data: SAME_B }, ...extras]
  const mpTotal = batch.reduce((s, f) => s + f.data.length, 0)
  const form = new FormData()
  form.append('path', MP_DIR)
  form.append('force', 'false')
  for (const f of batch) form.append('files', new Blob([f.data]), f.name)
  const mp = await api('POST', '/api/upload', form)
  check(
    'POST /api/upload → 200 + task_id',
    mp.status === 200 && typeof mp.json?.task_id === 'string',
    `${mp.status} ${mp.json?.message ?? ''}`
  )
  if (mp.json?.task_id) {
    const run = await waitTask(mp.json.task_id)
    printRows(run.rows, run.t0)
    checkMonotonic('① multipart 上传', run, mpTotal)
  }

  // 同名文件不互相覆盖：两个子目录里的「同 名.bin」各自是自己的内容。
  const gotA = await cloudBytes(`${MP_DIR}/甲/${SAME}`).catch((e) => ({ error: String(e) }))
  const gotB = await cloudBytes(`${MP_DIR}/乙/${SAME}`).catch((e) => ({ error: String(e) }))
  const same = (got, want) => !got.error && got.length === want.length && got[0] === want[0]
  check(
    '① 甲/同 名.bin 是自己的内容（没被乙的同名文件覆盖）',
    same(gotA, SAME_A),
    gotA.error ?? `${gotA.length} 字节，首字节 ${gotA[0]}`
  )
  check('① 乙/同 名.bin 是自己的内容', same(gotB, SAME_B), gotB.error ?? `${gotB.length} 字节，首字节 ${gotB[0]}`)

  // ---------- ② 本机目录上传 ----------
  console.log(`\n[② 本机目录上传：→ ${LOCAL_DIR}/${SRC_NAME}]`)
  const srcRoot = mkdtempSync(join(tmpdir(), 'cirrus-transfer-src-'))
  const src = join(srcRoot, SRC_NAME)
  let localTotal = 0
  const put = (rel) => {
    const data = sample()
    localTotal += data.length
    const file = join(src, rel)
    mkdirSync(join(file, '..'), { recursive: true })
    writeFileSync(file, data)
  }
  for (let i = 0; i < 10; i++) put(`t${i}.bin`)
  for (let i = 0; i < 10; i++) put(`a/s${i}.bin`)
  for (let i = 0; i < 10; i++) put(`b/c/d${i}.bin`)
  const up = await api('POST', '/api/upload/local', { local_path: src, remote_dir: LOCAL_DIR, force: false })
  check(
    'POST /api/upload/local → 200 + task_id',
    up.status === 200 && typeof up.json?.task_id === 'string',
    `${up.status} ${up.json?.message ?? ''}`
  )
  if (up.json?.task_id) {
    const run = await waitTask(up.json.task_id)
    printRows(run.rows, run.t0)
    checkMonotonic('② 本机目录上传', run, localTotal)
  }
  rmSync(srcRoot, { recursive: true, force: true })

  // ---------- ③ 多选「下载到…」：文件 + 目录 + 目录 ----------
  console.log('\n[③ 多选落盘：文件 + 目录 + 目录]')
  const inLocal = await list(`${LOCAL_DIR}/${SRC_NAME}`)
  const inB = await list(`${MP_DIR}/乙`)
  const treeBytes = async (dir) => {
    let sum = 0
    for (const item of await list(dir))
      sum += item.kind === 'dir' ? await treeBytes(`${dir}/${item.name}`) : (item.size ?? 0)
    return sum
  }
  const paths = [`${MP_DIR}/甲/${SAME}`, `${LOCAL_DIR}/${SRC_NAME}`, `${MP_DIR}/乙`]
  const dlTotal = SAME_A.length + (await treeBytes(`${LOCAL_DIR}/${SRC_NAME}`)) + (await treeBytes(`${MP_DIR}/乙`))
  check(
    '云端结构齐全（② 的三种子目录、① 的乙目录）',
    [inLocal.length, inB.length].every((n) => n > 0),
    `${inLocal.length} / ${inB.length} 项`
  )

  localTarget = mkdtempSync(join(tmpdir(), 'cirrus-transfer-dl-'))
  const download = async (overwrite) => {
    const r = await api('POST', '/api/downloads/local', { paths, local_dir: localTarget, overwrite })
    if (!r.json?.task_id) return { error: `${r.status} ${r.json?.message ?? ''}` }
    const run = await waitTask(r.json.task_id)
    printRows(run.rows, run.t0)
    return run
  }
  const first = await download(false)
  if (first.error) check('③ 第一次下载：建任务', false, first.error)
  else {
    checkMonotonic('③ 第一次下载', first, dlTotal)
    const disk = readFileSync(join(localTarget, SAME))
    check(
      '③ 落盘的文件内容正确',
      disk.length === SAME_A.length && disk[0] === 1,
      `${disk.length} 字节，首字节 ${disk[0]}`
    )
    check(
      '③ 落盘的目录结构保留',
      existsSync(join(localTarget, SRC_NAME, 'b', 'c')),
      readdirSync(join(localTarget, SRC_NAME)).join('、')
    )
  }

  // 再下载一次（不覆盖）：目标都已存在 → 整批跳过，成功收尾带备注，全程没有字节。
  const again = await download(false)
  if (again.error) check('③ 重复下载：建任务', false, again.error)
  else {
    check(
      '③ 重复下载：成功收尾、备注写明跳过',
      again.last?.status === 'finished' && /3 项已存在/.test(again.last?.note ?? ''),
      `${again.last?.status} ${again.last?.note ?? ''}`
    )
    check(
      '③ 重复下载：总量与已传都是 0',
      again.last?.total === 0 && again.last?.processed === 0,
      `${again.last?.processed} / ${again.last?.total}`
    )
  }

  // 覆盖模式再下载一次：旧目标挪开、整批重下，进度照常单调。
  const forced = await download(true)
  if (forced.error) check('③ 覆盖下载：建任务', false, forced.error)
  else {
    checkMonotonic('③ 覆盖下载', forced, dlTotal)
    const leftovers = readdirSync(localTarget).filter((n) => n.startsWith('.cirrus-'))
    check('③ 覆盖下载：没有留下 .cirrus-old-* / 暂存残留', leftovers.length === 0, leftovers.join('、'))
  }

  // ---------- ④ 流式上传：先登记、再边收边传 ----------
  {
    const STREAM_DIR = `${TMP}/stream`
    const RESUME_DIR = `${TMP}/stream2`
    const CONFLICT_DIR = `${TMP}/conflict`
    console.log(`\n[④ 流式上传：${STREAM_DIR}]`)
    // 80 个 1 MiB 的随机文件（共 80 MiB，超过后端 64 MiB 的暂存额度），分两层目录，含一个中文名。
    const big = Array.from({ length: 80 }, (_, i) => ({
      name: i === 0 ? '续 传.bin' : i < 60 ? `f${i}.bin` : `sub/g${i - 60}.bin`,
      data: randomBytes(MIB),
    }))
    const bigTotal = big.reduce((s, f) => s + f.data.length, 0)
    const beginBig = await begin(STREAM_DIR, big)
    check(
      '④ 登记 → 200 + task_id，没有要跳过的',
      beginBig.status === 200 && typeof beginBig.json?.task_id === 'string' && beginBig.json?.skip?.length === 0,
      `${beginBig.status} ${beginBig.json?.message ?? ''}`
    )
    if (beginBig.json?.task_id) {
      const taskId = beginBig.json.task_id
      await sleep(700)
      const seeded = latest(taskId)
      check(
        '④ 登记时任务就预登记了整批的量',
        seeded && seeded.total === bigTotal && seeded.processed === 0,
        `${seeded?.processed ?? '?'} / ${seeded?.total ?? '?'}（整批 ${bigTotal}）`
      )
      // 盯着服务器上这个任务的暂存目录（按任务 id 命名）：任何时刻都不该超过额度。
      const taskDir = join(CACHE_DIR, 'uploads', taskId)
      let peak = 0
      let sawFiles = false
      const watch = setInterval(() => {
        const bytes = dirBytes(taskDir)
        if (bytes > 0) sawFiles = true
        peak = Math.max(peak, bytes)
      }, 100)
      const sent = await streamData(STREAM_DIR, big, taskId)
      const atSendEnd = latest(taskId)
      clearInterval(watch)
      check(
        '④ 数据请求 → 200，回的是同一个任务',
        sent.status === 200 && sent.json?.task_id === taskId,
        `${sent.status} ${sent.error ?? sent.json?.message ?? ''}`
      )
      check(
        '④ 边收边传：数据还没发完，云端已经在传了（没等整批落盘）',
        atSendEnd && atSendEnd.status === 'running' && atSendEnd.processed >= 8 * MIB && atSendEnd.processed < bigTotal,
        `发完的那一刻已传 ${((atSendEnd?.processed ?? 0) / MIB).toFixed(1)} / ${(bigTotal / MIB).toFixed(0)} MiB`
      )
      check(
        '④ 服务器暂存目录的峰值不超过暂存额度',
        sawFiles && peak <= STAGING_BUDGET + MIB,
        `峰值 ${(peak / MIB).toFixed(1)} MiB（额度 ${STAGING_BUDGET / MIB} MiB，整批 ${(bigTotal / MIB).toFixed(0)} MiB）`
      )
      check(
        '④ 暂存峰值明显小于整批：不是先收完再传',
        peak < bigTotal - 8 * MIB,
        `峰值 ${(peak / MIB).toFixed(1)} MiB / 整批 ${(bigTotal / MIB).toFixed(0)} MiB`
      )
      const run = await waitTask(taskId)
      printRows(run.rows, run.t0)
      checkMonotonic('④ 流式上传', run, bigTotal)
      check('④ 收尾后暂存目录已清空', dirBytes(taskDir) === 0, `${(dirBytes(taskDir) / MIB).toFixed(1)} MiB`)
      check(
        '④ 中文文件名的文件落在自己的子路径上',
        (await list(STREAM_DIR)).some((item) => item.name === '续 传.bin' && item.size === MIB),
        ''
      )
      // 整批都在云端了：再登记一次不建任务、全部跳过。
      const again = await begin(STREAM_DIR, big)
      check(
        '④ 整批已在云端：再登记不建任务、全部跳过',
        again.status === 200 && again.json?.task_id === null && again.json?.skip?.length === big.length,
        `${again.status} 跳过 ${again.json?.skip?.length ?? '?'} / ${big.length}`
      )
    }

    // 发到一半断开（关机 / 断网）：已落盘的照传、任务按中断收尾；再拖入同一批只传剩下的。
    console.log(`\n[④ 中断续传：${RESUME_DIR}]`)
    const resumeBatch = Array.from({ length: 12 }, (_, i) => ({ name: `r${i}.bin`, data: randomBytes(MIB) }))
    const first = await begin(RESUME_DIR, resumeBatch)
    check(
      '④ 续传：登记 → 200 + task_id',
      first.status === 200 && typeof first.json?.task_id === 'string',
      `${first.status} ${first.json?.message ?? ''}`
    )
    if (first.json?.task_id) {
      const cut = await streamData(RESUME_DIR, resumeBatch, first.json.task_id, { abortAt: 5 * MIB })
      check('④ 续传：请求在发到第 5 个文件后被掐断', cut.aborted === true, `发出 ${cut.sent} 字节`)
      const run = await waitTask(first.json.task_id)
      check(
        '④ 续传：任务以失败收尾，原因写明已传几项、怎么续',
        run.last?.status === 'failed' && /重新拖入.*可续传/.test(run.last?.error ?? ''),
        run.last?.error ?? run.last?.status ?? '超时'
      )
      const uploaded = Number((run.last?.error ?? '').match(/已传 (\d+)\//)?.[1] ?? 0)
      check(
        '④ 续传：断开前落完盘的都传上了云端（没被整个丢掉）',
        uploaded >= 1 && uploaded < resumeBatch.length,
        `已传 ${uploaded}/${resumeBatch.length}`
      )
      const again = await begin(RESUME_DIR, resumeBatch)
      check(
        '④ 续传：再登记时已传的被跳过，只为剩下的建任务',
        again.status === 200 &&
          typeof again.json?.task_id === 'string' &&
          again.json?.skip?.length === uploaded &&
          resumeBatch.slice(0, uploaded).every((f) => again.json.skip.includes(f.name)),
        `跳过 ${again.json?.skip?.length ?? '?'}（已传 ${uploaded}）`
      )
      if (again.json?.task_id) {
        const rest = resumeBatch.filter((f) => !again.json.skip.includes(f.name))
        const sent = await streamData(RESUME_DIR, rest, again.json.task_id)
        check(
          '④ 续传：只发剩下的那些',
          sent.status === 200 && rest.length === resumeBatch.length - uploaded,
          `发了 ${rest.length} 个，${sent.status}`
        )
        const resumed = await waitTask(again.json.task_id)
        check(
          '④ 续传：续传任务成功收尾，备注写明跳过了几项',
          resumed.last?.status === 'finished' && new RegExp(`${uploaded} 项已存在`).test(resumed.last?.note ?? ''),
          `${resumed.last?.status} ${resumed.last?.note ?? resumed.last?.error ?? ''}`
        )
      }
      const onCloud = await list(RESUME_DIR)
      check(
        '④ 续传：12 个文件都在云端、大小都对',
        onCloud.length === resumeBatch.length &&
          resumeBatch.every((f) => onCloud.some((item) => item.name === f.name && item.size === f.data.length)),
        `${onCloud.length} 项`
      )
    }

    // 同名不同大小的冲突：没带 force 409 且不建任务；带 force 才建。
    console.log(`\n[④ 同名冲突：${CONFLICT_DIR}]`)
    const small = { name: '撞名.bin', data: randomBytes(10 * 1024) }
    const firstUp = await begin(CONFLICT_DIR, [small])
    if (firstUp.json?.task_id) {
      await streamData(CONFLICT_DIR, [small], firstUp.json.task_id)
      await waitTask(firstUp.json.task_id)
    }
    const bigger = { name: '撞名.bin', data: randomBytes(20 * 1024) }
    const clash = await begin(CONFLICT_DIR, [bigger])
    check(
      '④ 同名不同大小：没带 force → 409，不建任务',
      clash.status === 409 && /同名文件/.test(clash.json?.message ?? ''),
      `${clash.status} ${clash.json?.message ?? ''}`
    )
    const forced = await begin(CONFLICT_DIR, [bigger], true)
    check(
      '④ 同名不同大小：带 force → 200 + task_id',
      forced.status === 200 && typeof forced.json?.task_id === 'string',
      `${forced.status} ${forced.json?.message ?? ''}`
    )
    if (forced.json?.task_id) {
      await streamData(CONFLICT_DIR, [bigger], forced.json.task_id)
      const run = await waitTask(forced.json.task_id)
      check('④ 带 force 的上传：任务成功', run.last?.status === 'finished', run.last?.error ?? run.last?.status)
    }
    // 清单自检：重复的文件 400；撞上云端已有的目录，force 也 409。
    const dup = await begin(STREAM_DIR, [
      { name: 'a.bin', data: Buffer.alloc(1) },
      { name: 'a.bin', data: Buffer.alloc(1) },
    ])
    check('④ 清单里有重复的文件 → 400', dup.status === 400, `${dup.status} ${dup.json?.message ?? ''}`)
    const onFolder = await begin(STREAM_DIR, [{ name: 'sub', data: Buffer.alloc(1) }], true)
    check(
      '④ 清单里的文件撞上云端已有的目录 → 409（force 也不行）',
      onFolder.status === 409 && /同名目录/.test(onFolder.json?.message ?? ''),
      `${onFolder.status} ${onFolder.json?.message ?? ''}`
    )
    // 登记后一直不发数据：到点作废，暂存目录清掉，之后也不能再收数据。
    console.log('\n[④ 登记后不发数据（等 60 秒）]')
    const ghost = await begin(STREAM_DIR, [{ name: '过期.bin', data: Buffer.alloc(10) }])
    if (typeof ghost.json?.task_id === 'string') {
      const ghostDir = join(CACHE_DIR, 'uploads', ghost.json.task_id)
      const run = await waitTask(ghost.json.task_id, 90_000)
      check('④ 登记后 60 秒没人传数据：任务作废', run.last?.status === 'cancelled', run.last?.status ?? '超时')
      const late = await streamData(STREAM_DIR, [{ name: '过期.bin', data: Buffer.alloc(10) }], ghost.json.task_id)
      // 服务器在读请求体之前就回了 409：客户端这边可能拿到状态码，也可能先撞上连接被关
      check(
        '④ 作废后的任务不能再收数据',
        late.status === 409 || late.status === 0,
        `${late.status} ${late.json?.message ?? ''}`
      )
      check('④ 作废任务的暂存目录已清掉', !existsSync(ghostDir), '')
    } else {
      check('④ 登记后不发数据：登记成功', false, `${ghost.status} ${ghost.json?.message ?? ''}`)
    }
  }
} catch (e) {
  check('脚本执行中断', false, String(e).slice(0, 300))
} finally {
  abort.abort()
  await sse
  if (localTarget) rmSync(localTarget, { recursive: true, force: true })
  if (created) {
    try {
      const del = await api('POST', '/api/files/delete', { path: TMP, recursive: true })
      console.log(`\n清理：删除临时目录 ${del.status} ${del.json?.message ?? ''}`)
      const hit = await waitInRecycle(TMP_BASE, 60_000)
      if (hit && hit.name === TMP_BASE && hit.is_dir === true) {
        const purge = await api('POST', '/api/recycle/delete', { ids: [hit.id] })
        console.log(`清理：回收站条目彻底删除 ${purge.status}`)
      } else {
        console.log(`清理：回收站里没等到自己的条目（${hit ? '形态不符，未删除' : '未找到'}），临时目录名 ${TMP_BASE}`)
      }
    } catch (e) {
      console.log(`清理出错：${String(e).slice(0, 200)}；临时目录名 ${TMP_BASE}`)
    }
  }
}

const failed = results.filter((x) => !x).length
console.log(`\n合计 ${results.length} 项，失败 ${failed} 项`)
process.exit(failed ? 1 : 0)
