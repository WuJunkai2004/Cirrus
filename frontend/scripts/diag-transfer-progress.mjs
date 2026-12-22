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
// ⑤ 带哈希的流式直传（begin 清单条目可带 sha256）：带哈希的文件字节经内存管道直接进库的
//    upload_stream，服务器磁盘不落文件、不占暂存额度；云端按哈希秒传时库不读输入，任务备注
//    写「N 项秒传」。哈希不符 / 字段比清单小 → 该文件失败、云端无条目；字段比清单大 → 整个
//    数据请求被拒；sha256 形状不对 → 整个登记 400。本段约 360 MiB 自造随机样本。
//    改 api/upload.rs 的 begin / stream_field / pump_stream / run_streamed 后跑。
//    （进度单调沿用 checkMonotonic，⑤1/⑤2/⑤3/⑤9/⑤10 每批都过同一套断言。）
// 写操作只落在 /cirrus-test/cirrus-transfer-<时间戳>/（自建目录，样本是自己造的随机字节；
// ①~③ 约 1.5 MiB，④ 约 100 MiB）；③ 对云端只读、落到本机临时目录。结束删自建目录，并把自己的
// 回收站条目按「id + 完整名字」彻底删除。绝不清空回收站、不做模糊批删。
// 前置：调试服务运行在 13900 且已登录，且与本脚本在同一台机器上（④ 要看它的缓存目录）。
import { createHash, randomBytes } from 'node:crypto'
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
/** 环境不配合时的让路（如秒传没命中、没法比耗时）：只记录，不进失败数。 */
const skipped = []
const skip = (name, detail = '') => {
  skipped.push(name)
  console.log(`SKIP  ${name}${detail ? '  ' + detail : ''}`)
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

  // ---------- ⑤ 带哈希的流式直传：begin 清单可带 sha256，字节经内存管道不落盘 ----------
  {
    const HASH = `${TMP}/hash`
    console.log(`\n[⑤ 带哈希的流式直传：${HASH}]`)

    const hashOf = (buf) => createHash('sha256').update(buf).digest('hex')

    /** 由一个随机块按需拼接的「大文件」：整体不驻留内存，SHA-256 与任意位置的分段现算。 */
    const pseudoFile = (total, blockLen = 8 * MIB) => {
      const block = randomBytes(Math.min(blockLen, total))
      const at = (offset, len) => {
        const out = Buffer.alloc(len)
        let done = 0
        while (done < len) {
          const pos = (offset + done) % block.length
          const n = Math.min(len - done, block.length - pos)
          block.copy(out, done, pos, pos + n)
          done += n
        }
        return out
      }
      const h = createHash('sha256')
      for (let left = total; left > 0;) {
        const n = Math.min(left, block.length)
        h.update(n === block.length ? block : block.subarray(0, n))
        left -= n
      }
      return { size: total, sha256: h.digest('hex'), at }
    }

    /** ⑤ 的登记：条目显式给 size（可故意与实际发的不一致），sha256 有就带上。 */
    const beginPlan = (dir, plan, force = false) =>
      api('POST', '/api/upload/begin', {
        path: dir,
        force,
        files: plan.map((f) => ({
          name: f.name,
          size: f.size,
          ...(f.sha256 === undefined ? {} : { sha256: f.sha256 }),
        })),
      })

    /** ⑤ 采样服务器暂存目录（按任务 id）：stop() 返回采样期间的峰值字节数。 */
    const watchStaging = (taskId, intervalMs = 100) => {
      const taskDir = join(CACHE_DIR, 'uploads', taskId)
      let peak = 0
      const timer = setInterval(() => {
        peak = Math.max(peak, dirBytes(taskDir))
      }, intervalMs)
      return {
        stop: () => {
          clearInterval(timer)
          return peak
        },
      }
    }

    /**
     * ⑤ 的流式发数据（可分段、可外部取消）：entries 每项 `{ name, parts, at? }`，parts
     * 顺序发送——Buffer 直接发；`{ len, delayMs? }` 用 `at(offset, len)` 现造内容，发完停
     * delayMs（默认 partDelayMs）。返回 `{ done, abort, sentSoFar }`：done 与 ④ 的
     * streamData 同形状；abort() 从外部掐断请求；sentSoFar() 报告已交出的字节数。
     */
    function streamUpload(target, entries, taskId, { partDelayMs = 300 } = {}) {
      const controller = new AbortController()
      const encoder = new TextEncoder()
      const boundary = `----cirrusdiag${TS}h${Math.random().toString(36).slice(2)}`
      let sent = 0
      async function* parts() {
        yield encoder.encode(
          `--${boundary}\r\nContent-Disposition: form-data; name="path"\r\n\r\n${target}\r\n` +
            `--${boundary}\r\nContent-Disposition: form-data; name="force"\r\n\r\nfalse\r\n`
        )
        for (const f of entries) {
          yield encoder.encode(
            `--${boundary}\r\nContent-Disposition: form-data; name="files"; filename="${f.name}"\r\n` +
              'Content-Type: application/octet-stream\r\n\r\n'
          )
          let offset = 0
          for (const part of f.parts) {
            const buf = Buffer.isBuffer(part) ? part : f.at(offset, part.len)
            yield buf
            sent += buf.length
            offset += buf.length
            await sleep(Buffer.isBuffer(part) ? 0 : (part.delayMs ?? partDelayMs))
          }
          yield encoder.encode('\r\n')
        }
        yield encoder.encode(`--${boundary}--\r\n`)
      }
      const done = (async () => {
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
      })()
      return { done, abort: () => controller.abort(), sentSoFar: () => sent }
    }

    // —— ⑤1 单个 80 MiB 文件带正确 sha256：任务成功、云端一致、全程不落盘 ——
    const DIRECT = `${HASH}/direct`
    const big80 = pseudoFile(80 * MIB)
    const directName = '直传-80M.bin'
    let directMs = 0
    let directEndAt = 0
    const begin1 = await beginPlan(DIRECT, [{ name: directName, size: big80.size, sha256: big80.sha256 }])
    check(
      '⑤1 登记 → 200 + task_id，没有要跳过的',
      begin1.status === 200 && typeof begin1.json?.task_id === 'string' && begin1.json?.skip?.length === 0,
      `${begin1.status} ${begin1.json?.message ?? ''}`
    )
    if (begin1.json?.task_id) {
      const watch1 = watchStaging(begin1.json.task_id)
      const t1 = Date.now()
      const sent1 = await streamUpload(
        DIRECT,
        [{ name: directName, at: big80.at, parts: Array.from({ length: 10 }, () => ({ len: 8 * MIB })) }],
        begin1.json.task_id
      ).done
      check('⑤1 数据请求 → 200', sent1.status === 200, `${sent1.status} ${sent1.json?.message ?? ''}`)
      const run1 = await waitTask(begin1.json.task_id)
      directMs = Date.now() - t1
      directEndAt = Date.now()
      const peak1 = watch1.stop()
      printRows(run1.rows, run1.t0)
      checkMonotonic('⑤1 单文件直传', run1, 80 * MIB)
      check('⑤1 全程不落盘：暂存目录峰值 = 0', peak1 === 0, `峰值 ${(peak1 / MIB).toFixed(2)} MiB`)
      const items1 = await list(DIRECT)
      check(
        '⑤1 云端出现且大小一致',
        items1.some((item) => item.name === directName && item.size === big80.size),
        `${items1.length} 项`
      )
    }

    // —— ⑤2 边收边传：3 个小文件 + 1 个慢慢发的大文件，请求结束前小文件已在云端 ——
    const STREAM2 = `${HASH}/stream`
    const smalls = [0, 1, 2].map((i) => {
      const data = randomBytes(MIB)
      return { name: `边收-s${i}.bin`, size: data.length, sha256: hashOf(data), data }
    })
    const smallsTotal = smalls.reduce((s, f) => s + f.size, 0)
    const big60 = pseudoFile(60 * MIB)
    const big60Name = '慢慢发-60M.bin'
    const begin2 = await beginPlan(STREAM2, [
      ...smalls.map(({ name, size, sha256 }) => ({ name, size, sha256 })),
      { name: big60Name, size: big60.size, sha256: big60.sha256 },
    ])
    check(
      '⑤2 登记 → 200 + task_id',
      begin2.status === 200 && typeof begin2.json?.task_id === 'string',
      `${begin2.status} ${begin2.json?.message ?? ''}`
    )
    if (begin2.json?.task_id) {
      const taskId2 = begin2.json.task_id
      const up2 = streamUpload(
        STREAM2,
        [
          ...smalls.map(({ name, data }) => ({ name, parts: [data] })),
          {
            name: big60Name,
            at: big60.at,
            parts: Array.from({ length: 6 }, () => ({ len: 10 * MIB, delayMs: 2500 })),
          },
        ],
        taskId2
      )
      let settled2 = false
      up2.done.then(() => {
        settled2 = true
      })
      // 小文件传完的信号走任务进度（processed 攒到三个小文件的量，队列按顺序处理），
      // 不走目录列表——列表接口会把首次拉到的快照写进 5 分钟缓存，轮询太早会把缓存
      // 钉死在空列表上，之后怎么轮都是旧的。
      const readyAt = Date.now()
      while (Date.now() - readyAt < 60_000 && (latest(taskId2)?.processed ?? 0) < smallsTotal) {
        await sleep(500)
      }
      await sleep(3000) // 给云端列表一点一致性延迟的余量
      let sawEarly = false
      let stillRunning = false
      const t2 = Date.now()
      while (!settled2 && Date.now() - t2 < 30_000) {
        const items = await list(STREAM2)
        if (smalls.every((f) => items.some((item) => item.name === f.name && item.size === f.size))) {
          sawEarly = true
          stillRunning = !settled2
          break
        }
        await sleep(1500)
      }
      check(
        '⑤2 边收边传：数据请求结束前，前 3 个小文件已在云端',
        sawEarly && stillRunning,
        sawEarly ? (stillRunning ? '看到时请求仍在发' : '看到时请求已结束') : '30 秒内没等到'
      )
      const sent2 = await up2.done
      check('⑤2 数据请求 → 200', sent2.status === 200, `${sent2.status} ${sent2.json?.message ?? ''}`)
      const run2 = await waitTask(taskId2)
      printRows(run2.rows, run2.t0)
      checkMonotonic('⑤2 边收边传', run2, smallsTotal + big60.size)
      const items2 = await list(STREAM2)
      check(
        '⑤2 云端 4 个文件都在、大小都对',
        smalls.every((f) => items2.some((item) => item.name === f.name && item.size === f.size)) &&
          items2.some((item) => item.name === big60Name && item.size === big60.size),
        `${items2.length} 项`
      )
    }

    // —— ⑤3 秒传：同一份内容换个名字再传一次（force）；备注写「秒传」、耗时明显更短 ——
    const INSTANT = `${HASH}/instant`
    const instantName = '秒传-80M.bin'
    const gapMs = directEndAt > 0 ? Date.now() - directEndAt : -1
    if (gapMs >= 0) {
      console.log(`   观察：第一次直传完成 → 第二次登记，间隔 ${(gapMs / 1000).toFixed(1)} 秒（有些云盘的秒传有延迟）`)
    }
    const begin3 = await beginPlan(INSTANT, [{ name: instantName, size: big80.size, sha256: big80.sha256 }], true)
    check(
      '⑤3 秒传：登记 → 200 + task_id',
      begin3.status === 200 && typeof begin3.json?.task_id === 'string',
      `${begin3.status} ${begin3.json?.message ?? ''}`
    )
    if (begin3.json?.task_id) {
      const watch3 = watchStaging(begin3.json.task_id)
      const t3 = Date.now()
      const sent3 = await streamUpload(
        INSTANT,
        [{ name: instantName, at: big80.at, parts: Array.from({ length: 10 }, () => ({ len: 8 * MIB })) }],
        begin3.json.task_id
      ).done
      const run3 = await waitTask(begin3.json.task_id)
      const ms3 = Date.now() - t3
      const peak3 = watch3.stop()
      printRows(run3.rows, run3.t0)
      checkMonotonic('⑤3 秒传', run3, 80 * MIB)
      const instantHeld = /秒传/.test(run3.last?.note ?? '')
      console.log(
        `   观察：秒传${instantHeld ? '成立' : '未命中（云盘去重可能有延迟）'}；第一次 ${(directMs / 1000).toFixed(1)} 秒，第二次 ${(ms3 / 1000).toFixed(1)} 秒`
      )
      check('⑤3 秒传：备注写明秒传', instantHeld, `${run3.last?.note ?? '（无备注）'}`)
      const items3 = await list(INSTANT)
      check(
        '⑤3 秒传：云端出现，大小一致',
        items3.some((item) => item.name === instantName && item.size === big80.size),
        `${items3.length} 项`
      )
      if (instantHeld && directMs > 0) {
        check(
          '⑤3 秒传：第二次明显更快',
          ms3 < directMs * 0.5,
          `第二次 ${(ms3 / 1000).toFixed(1)} 秒 / 第一次 ${(directMs / 1000).toFixed(1)} 秒`
        )
      } else if (!instantHeld) {
        skip(
          '⑤3 秒传：第二次明显更快',
          `秒传未命中，无法比较（第一次 ${(directMs / 1000).toFixed(1)} 秒，第二次 ${(ms3 / 1000).toFixed(1)} 秒）`
        )
      } else {
        skip('⑤3 秒传：第二次明显更快', '第一次直传没跑成，没有可比的耗时')
      }
      check('⑤3 秒传：暂存峰值 = 0（秒传也不落盘）', peak3 === 0, `峰值 ${(peak3 / MIB).toFixed(2)} MiB`)
    }

    // —— ⑤4 哈希不符：该文件失败、云端无条目、暂存仍为 0 ——
    const EDGE = `${HASH}/edge`
    const badPf = pseudoFile(2 * MIB)
    const begin4 = await beginPlan(EDGE, [{ name: '坏哈希.bin', size: badPf.size, sha256: '0'.repeat(64) }])
    check(
      '⑤4 哈希不符：登记 → 200 + task_id',
      begin4.status === 200 && typeof begin4.json?.task_id === 'string',
      `${begin4.status} ${begin4.json?.message ?? ''}`
    )
    if (begin4.json?.task_id) {
      const watch4 = watchStaging(begin4.json.task_id)
      const sent4 = await streamUpload(
        EDGE,
        [{ name: '坏哈希.bin', at: badPf.at, parts: [{ len: badPf.size }] }],
        begin4.json.task_id
      ).done
      check(
        '⑤4 哈希不符：数据请求 → 200（单文件失败不停整批）',
        sent4.status === 200,
        `${sent4.status} ${sent4.json?.message ?? ''}`
      )
      const run4 = await waitTask(begin4.json.task_id)
      check(
        '⑤4 哈希不符：任务失败且原因可读',
        run4.last?.status === 'failed' && /上传失败/.test(run4.last?.error ?? ''),
        `${run4.last?.status ?? '超时'} ${run4.last?.error ?? ''}`
      )
      check('⑤4 哈希不符：云端无此条目', !(await list(EDGE)).some((item) => item.name === '坏哈希.bin'), '')
      check('⑤4 哈希不符：暂存峰值 = 0', watch4.stop() === 0, '')
    }

    // —— ⑤5 字段比清单小 / 比清单大：都不成功、云端无条目 ——
    const shortPf = pseudoFile(5 * MIB)
    const begin5a = await beginPlan(EDGE, [{ name: '短了.bin', size: shortPf.size, sha256: shortPf.sha256 }])
    check(
      '⑤5 字段比清单小：登记 → 200 + task_id',
      begin5a.status === 200 && typeof begin5a.json?.task_id === 'string',
      `${begin5a.status} ${begin5a.json?.message ?? ''}`
    )
    if (begin5a.json?.task_id) {
      const watch5a = watchStaging(begin5a.json.task_id)
      // 声明 5 MiB 只发 1 MiB：库按声明大小 read_exact，字段在 EOF 处提前结束 → 该文件失败。
      const sent5a = await streamUpload(
        EDGE,
        [{ name: '短了.bin', at: shortPf.at, parts: [{ len: MIB }] }],
        begin5a.json.task_id
      ).done
      check(
        '⑤5 字段比清单小：数据请求 → 200（字段在 EOF 处收完）',
        sent5a.status === 200,
        `${sent5a.status} ${sent5a.json?.message ?? ''}`
      )
      const run5a = await waitTask(begin5a.json.task_id)
      check(
        '⑤5 字段比清单小：任务失败且原因可读',
        run5a.last?.status === 'failed' && /上传失败/.test(run5a.last?.error ?? ''),
        `${run5a.last?.status ?? '超时'} ${run5a.last?.error ?? ''}`
      )
      check('⑤5 字段比清单小：云端无此条目', !(await list(EDGE)).some((item) => item.name === '短了.bin'), '')
      check('⑤5 字段比清单小：暂存峰值 = 0', watch5a.stop() === 0, '')
    }
    const overData = randomBytes(2 * MIB)
    const begin5b = await beginPlan(EDGE, [{ name: '超了.bin', size: MIB, sha256: hashOf(overData) }])
    check(
      '⑤5 字段比清单大：登记 → 200 + task_id',
      begin5b.status === 200 && typeof begin5b.json?.task_id === 'string',
      `${begin5b.status} ${begin5b.json?.message ?? ''}`
    )
    if (begin5b.json?.task_id) {
      // 声明 1 MiB 实发 2 MiB：泵在累计字节越过声明大小时立即拦下，整个数据请求被拒；
      // 声明的哈希是整份实发内容的——就算库恰好收满声明的 1 MiB，摘要核对也过不了。
      const sent5b = await streamUpload(EDGE, [{ name: '超了.bin', parts: [overData] }], begin5b.json.task_id).done
      check(
        '⑤5 字段比清单大：数据请求被拒（400 或连接中断）',
        sent5b.status === 400 || sent5b.status === 0,
        `${sent5b.status} ${sent5b.json?.message ?? ''}`
      )
      const run5b = await waitTask(begin5b.json.task_id)
      check(
        '⑤5 字段比清单大：任务失败且原因可读',
        run5b.last?.status === 'failed' && /清单不符|超过声明/.test(run5b.last?.error ?? ''),
        `${run5b.last?.status ?? '超时'} ${run5b.last?.error ?? ''}`
      )
      check('⑤5 字段比清单大：云端无此条目', !(await list(EDGE)).some((item) => item.name === '超了.bin'), '')
    }

    // —— ⑤6 sha256 形状不对 → 400，不建任务 ——
    const BAD = `${HASH}/bad`
    const idsBefore = new Set(((await api('GET', '/api/transfers')).json ?? []).map((t) => t.id))
    const bad1 = await beginPlan(BAD, [{ name: '坏形状.bin', size: 10, sha256: 'z'.repeat(64) }])
    const bad2 = await beginPlan(BAD, [{ name: '短形状.bin', size: 10, sha256: 'ba7816bf' }])
    check(
      '⑤6 sha256 不是 64 位十六进制 → 400（非十六进制字符）',
      bad1.status === 400 && /sha256/.test(bad1.json?.message ?? ''),
      `${bad1.status} ${bad1.json?.message ?? ''}`
    )
    check(
      '⑤6 sha256 不是 64 位十六进制 → 400（位数不足）',
      bad2.status === 400 && /sha256/.test(bad2.json?.message ?? ''),
      `${bad2.status} ${bad2.json?.message ?? ''}`
    )
    const idsAfter = ((await api('GET', '/api/transfers')).json ?? []).map((t) => t.id)
    check(
      '⑤6 任务列表没有新增',
      idsAfter.every((id) => idsBefore.has(id)),
      `之前 ${idsBefore.size} 个，之后 ${idsAfter.length} 个`
    )

    // —— ⑤7 取消：200 MiB 发到约一半时取消任务；之后立刻再传小文件照常成功 ——
    const CANCEL = `${HASH}/cancel`
    const cancelPf = pseudoFile(200 * MIB)
    const cancelName = '取消-200M.bin'
    const begin7 = await beginPlan(CANCEL, [{ name: cancelName, size: cancelPf.size, sha256: cancelPf.sha256 }])
    check(
      '⑤7 取消：登记 → 200 + task_id',
      begin7.status === 200 && typeof begin7.json?.task_id === 'string',
      `${begin7.status} ${begin7.json?.message ?? ''}`
    )
    if (begin7.json?.task_id) {
      const taskId7 = begin7.json.task_id
      const up7 = streamUpload(
        CANCEL,
        [
          {
            name: cancelName,
            at: cancelPf.at,
            parts: Array.from({ length: 20 }, () => ({ len: 10 * MIB, delayMs: 200 })),
          },
        ],
        taskId7
      )
      // 发到约一半（100 MiB）再取消；等不到就在当前位置取消，照样成立。
      const halfAt = Date.now()
      while (up7.sentSoFar() < 100 * MIB && Date.now() - halfAt < 120_000) await sleep(500)
      const sentAtCancel = up7.sentSoFar()
      const del7 = await api('DELETE', `/api/transfers/${taskId7}`)
      check(
        '⑤7 取消：DELETE → 200',
        del7.status === 200 && del7.json?.status === 'cancelled',
        `${del7.status} ${del7.json?.message ?? ''}`
      )
      up7.abort()
      const t7 = Date.now()
      const run7 = await waitTask(taskId7, 30_000)
      check(
        '⑤7 取消：任务 30 秒内到终态（取消）',
        run7.last?.status === 'cancelled',
        `${run7.last?.status ?? '超时'}（取消时已发 ${Math.round(sentAtCancel / MIB)} MiB / 200 MiB，等了 ${((Date.now() - t7) / 1000).toFixed(1)} 秒）`
      )
      const settled7 = await Promise.race([up7.done, sleep(35_000).then(() => null)])
      check(
        '⑤7 取消：数据请求随之结束',
        settled7 !== null,
        settled7 ? `status=${settled7.status} aborted=${settled7.aborted}` : '35 秒未结束'
      )
      await sleep(5000)
      const items7 = await list(CANCEL)
      check('⑤7 取消：云端无此条目', !items7.some((item) => item.name === cancelName), `${items7.length} 项`)
      // 没有残留的卡死状态：取消后立刻再发一个小文件的任务照常成功。
      const recData = randomBytes(MIB)
      const begin7b = await beginPlan(CANCEL, [
        { name: '恢复-小文件.bin', size: recData.length, sha256: hashOf(recData) },
      ])
      if (begin7b.json?.task_id) {
        const sent7b = await streamUpload(CANCEL, [{ name: '恢复-小文件.bin', parts: [recData] }], begin7b.json.task_id)
          .done
        const run7b = await waitTask(begin7b.json.task_id, 120_000)
        check(
          '⑤7 取消后立刻再传：照常成功',
          sent7b.status === 200 && run7b.last?.status === 'finished',
          `数据 ${sent7b.status}，任务 ${run7b.last?.status ?? '超时'} ${run7b.last?.error ?? ''}`
        )
      } else {
        check('⑤7 取消后立刻再传：登记成功', false, `${begin7b.status} ${begin7b.json?.message ?? ''}`)
      }
    }

    // —— ⑤9 带子路径（目录拖拽）的带哈希文件落进对应子目录 ——
    const SUB = `${HASH}/sub`
    const subData = randomBytes(MIB)
    const begin9 = await beginPlan(SUB, [{ name: '子/带哈希.bin', size: subData.length, sha256: hashOf(subData) }])
    check(
      '⑤9 子路径：登记 → 200 + task_id',
      begin9.status === 200 && typeof begin9.json?.task_id === 'string',
      `${begin9.status} ${begin9.json?.message ?? ''}`
    )
    if (begin9.json?.task_id) {
      const sent9 = await streamUpload(SUB, [{ name: '子/带哈希.bin', parts: [subData] }], begin9.json.task_id).done
      const run9 = await waitTask(begin9.json.task_id)
      printRows(run9.rows, run9.t0)
      checkMonotonic('⑤9 子路径直传', run9, MIB)
      let inSub = await list(`${SUB}/子`)
      let atTop = await list(SUB)
      if (!inSub.some((item) => item.name === '带哈希.bin')) {
        await sleep(3000)
        inSub = await list(`${SUB}/子`)
        atTop = await list(SUB)
      }
      check(
        '⑤9 子路径：文件落进对应子目录（顶层没有平铺的副本）',
        inSub.some((item) => item.name === '带哈希.bin' && item.size === subData.length) &&
          !atTop.some((item) => item.name === '带哈希.bin'),
        `子目录 ${inSub.length} 项 / 顶层 ${atTop.map((i) => i.name).join('、') || '（空）'}`
      )
    }

    // —— ⑤10 混批：同一请求一个带 sha256、一个不带；不带哈希的走落盘 ——
    const MIX = `${HASH}/mix`
    const mixHashed = pseudoFile(8 * MIB)
    const mixDisk = randomBytes(20 * MIB)
    const begin10 = await beginPlan(MIX, [
      { name: 'mix-直传.bin', size: mixHashed.size, sha256: mixHashed.sha256 },
      { name: 'mix-落盘.bin', size: mixDisk.length },
    ])
    check(
      '⑤10 混批：登记 → 200 + task_id',
      begin10.status === 200 && typeof begin10.json?.task_id === 'string',
      `${begin10.status} ${begin10.json?.message ?? ''}`
    )
    if (begin10.json?.task_id) {
      const watch10 = watchStaging(begin10.json.task_id)
      const sent10 = await streamUpload(
        MIX,
        [
          { name: 'mix-直传.bin', at: mixHashed.at, parts: [{ len: mixHashed.size }] },
          { name: 'mix-落盘.bin', parts: [mixDisk] },
        ],
        begin10.json.task_id
      ).done
      const peak10 = watch10.stop()
      const run10 = await waitTask(begin10.json.task_id)
      printRows(run10.rows, run10.t0)
      checkMonotonic('⑤10 混批', run10, mixHashed.size + mixDisk.length)
      check('⑤10 混批：不带哈希的走了落盘（暂存峰值 > 0）', peak10 > 0, `峰值 ${(peak10 / MIB).toFixed(1)} MiB`)
      check('⑤10 混批：暂存峰值 ≤ 64 MiB 额度', peak10 <= STAGING_BUDGET, `峰值 ${(peak10 / MIB).toFixed(1)} MiB`)
      const items10 = await list(MIX)
      check(
        '⑤10 混批：两个文件都在云端、大小一致',
        items10.some((item) => item.name === 'mix-直传.bin' && item.size === mixHashed.size) &&
          items10.some((item) => item.name === 'mix-落盘.bin' && item.size === mixDisk.length),
        `${items10.length} 项`
      )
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
if (skipped.length) console.log(`跳过 ${skipped.length} 项：${skipped.join('、')}`)
process.exit(failed ? 1 : 0)
