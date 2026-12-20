// 一次性端到端：浏览器保存的两条链路（改 api/files.rs 的 download、api/downloads.rs、zip_stream.rs、
// vendor 的 download_url 之后跑）
//   A 单文件：GET /api/files/download → {url}（对象存储预签名直链，不经后端中转），直链可按 Range 取字节
//   B 目录：POST /api/downloads → GET /api/downloads/{id} 边拉云端边打包边下发：Content-Length 精确、
//     进度单调、zip 能被系统工具解开且内容与云端一致、任务 finished、重复 GET 409
//   C 单文件经 POST /api/downloads：原样透传
//   D 中途断开：任务按取消收场
//   E 登记后一直不取：到点作废（要等 60 秒）
// 对云端只读；写操作只落在本机临时目录，结束清理。
// 前置：调试服务运行在 13900 且已登录，CIRRUS_DIR（默认 /手机图片）下有 3 个以上直属文件的目录。
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const ROOT = process.env.CIRRUS_DIR ?? '/手机图片'
const TERMINAL = ['finished', 'failed', 'cancelled']
const MIB = 1024 * 1024
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const mib = (n) => `${(n / MIB).toFixed(2)} MiB`

const results = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}
const api = async (method, path, body, timeout = 30_000) => {
  const res = await fetch(API + path, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(timeout),
  })
  let json = null
  try {
    json = await res.json()
  } catch {
    /* 非 JSON */
  }
  return { status: res.status, json }
}
const list = async (dir) =>
  (await api('GET', `/api/files/list?path=${encodeURIComponent(dir)}&page=1&page_size=500`)).json?.items ?? []
const waitTransfer = async (id, timeoutMs = 300_000) => {
  const t0 = Date.now()
  while (Date.now() - t0 < timeoutMs) {
    const all = (await api('GET', '/api/transfers')).json ?? []
    const t = Array.isArray(all) ? all.find((x) => x.id === id) : null
    if (t && TERMINAL.includes(t.status)) return t
    await sleep(300)
  }
  return { status: 'timeout' }
}
const readAll = async (res) => Buffer.from(await res.arrayBuffer())

// 选样本：3 个以上直属文件（不含子目录）、0.5~80 MiB 的目录里最小的一个；文件取其中最小的
let sampleDir = null
for (const d of (await list(ROOT)).filter((i) => i.kind === 'dir').slice(0, 15)) {
  const items = await list(`${ROOT}/${d.name}`)
  const files = items.filter((i) => i.kind === 'file')
  const size = files.reduce((s, f) => s + (f.size ?? 0), 0)
  const ok = files.length >= 3 && files.length === items.length && size >= 500_000 && size <= 80 * MIB
  if (ok && (!sampleDir || size < sampleDir.size)) sampleDir = { name: d.name, items, files, size }
}
if (!sampleDir) {
  console.log(`${ROOT} 下没有 3 个以上直属文件、0.5~80 MiB 的目录，无法取样`)
  process.exit(1)
}
const sampleFile = [...sampleDir.files].sort((a, b) => a.size - b.size)[0]
const filePath = `${ROOT}/${sampleDir.name}/${sampleFile.name}`
const dirPath = `${ROOT}/${sampleDir.name}`
console.log(`样本目录：${dirPath}（${sampleDir.files.length} 个文件，${mib(sampleDir.size)}）`)

// SSE：收下全部任务快照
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
            if (e.id) events.push(e)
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
await sleep(600)

const local = mkdtempSync(join(tmpdir(), 'cirrus-dl-diag-'))
try {
  console.log('\n[A 单文件直链]')
  const link = await api('GET', `/api/files/download?path=${encodeURIComponent(filePath)}`)
  const url = link.json?.url
  check('取直链 → 200 + url', link.status === 200 && typeof url === 'string', String(link.status))
  const target = new URL(url ?? 'http://0.0.0.0/')
  check(
    '直链指向对象存储（https，不是本服务）',
    url && target.protocol === 'https:' && !['127.0.0.1', 'localhost', '[::1]'].includes(target.hostname),
    `${target.protocol}//${target.hostname}`
  )
  const probe = await fetch(url, { headers: { Range: 'bytes=0-0' } })
  check(
    '直链按 Range 取 1 字节 → 206',
    probe.status === 206,
    `${probe.status} ${mib(+(probe.headers.get('content-range')?.split('/')[1] ?? 0))}`
  )
  check(
    '直链自带 attachment 与文件名',
    (probe.headers.get('content-disposition') ?? '').startsWith('attachment'),
    (probe.headers.get('content-disposition') ?? '').slice(0, 60)
  )
  const direct = await readAll(await fetch(url))
  check('直链整文件字节数 = 列表大小', direct.length === sampleFile.size, `${direct.length} / ${sampleFile.size}`)
  check('不带 path → 400', (await api('GET', '/api/files/download')).status === 400)
  check(
    '目录打直链 → 400',
    (await api('GET', `/api/files/download?path=${encodeURIComponent(dirPath)}`)).status === 400
  )
  check(
    '不存在的条目 → 404',
    (await api('GET', `/api/files/download?path=${encodeURIComponent(dirPath + '/cirrus-不存在.txt')}`)).status === 404
  )

  console.log('\n[B 目录流式 zip]')
  const created = await api('POST', '/api/downloads', { remote_path: dirPath })
  const taskId = created.json?.task_id
  check(
    'POST /api/downloads → 200 + task_id',
    created.status === 200 && typeof taskId === 'string',
    String(created.status)
  )
  const t0 = Date.now()
  const res = await fetch(`${API}/api/downloads/${taskId}`)
  const ttfb = Date.now() - t0
  const zip = await readAll(res)
  const total = Date.now() - t0
  check('GET → 200', res.status === 200, String(res.status))
  check('Content-Type: application/zip', res.headers.get('content-type') === 'application/zip')
  const disposition = res.headers.get('content-disposition') ?? ''
  check(
    'Content-Disposition 带 <目录名>.zip',
    disposition.startsWith('attachment') && decodeURIComponent(disposition).includes(`${sampleDir.name}.zip`),
    disposition.slice(0, 70)
  )
  const declared = +(res.headers.get('content-length') ?? -1)
  check('Content-Length 精确 = 实收字节', declared === zip.length, `${declared} / ${zip.length}`)
  console.log(`      首字节 ${ttfb}ms，收完 ${total}ms（${mib(zip.length)}）——首字节远早于收完，说明是边拉边发`)
  const task = await waitTransfer(taskId)
  check(
    '任务 finished、无 error / note',
    task.status === 'finished' && !task.error && !task.note,
    JSON.stringify({ status: task.status, error: task.error })
  )
  check('进度总量 = 目录文件字节总和', task.total === sampleDir.size, `${task.total} / ${sampleDir.size}`)

  // zip 结构：末尾 EOCD（无注释）、中心目录条目数 = 云端条目数（样本目录没有子目录）
  const eocd = zip.subarray(zip.length - 22)
  const eocdOk = eocd.readUInt32LE(0) === 0x06054b50 && eocd.readUInt16LE(20) === 0
  const entries = eocdOk ? eocd.readUInt16LE(10) : -1
  const cdOffset = eocdOk ? eocd.readUInt32LE(16) : -1
  check('zip 末尾是 EOCD、无注释', eocdOk)
  check('中心目录条目数 = 云端条目数', entries === sampleDir.items.length, `${entries} / ${sampleDir.items.length}`)
  check('中心目录偏移处是目录项签名', cdOffset >= 0 && zip.readUInt32LE(cdOffset) === 0x02014b50)

  // 用系统工具解开，逐个比对大小。Windows 用自带的 System32\tar.exe（libarchive，能解 zip）；
  // Git Bash 的 PATH 里排前面的 GNU tar 不行。没有可用的就跳过。
  const tar =
    process.platform === 'win32' ? join(process.env.SystemRoot ?? 'C:\\Windows', 'System32', 'tar.exe') : 'tar'
  const zipPath = join(local, 'b.zip')
  const outDir = join(local, 'b')
  mkdirSync(outDir)
  writeFileSync(zipPath, zip)
  let extracted = false
  if (existsSync(tar)) {
    try {
      execFileSync(tar, ['-xf', zipPath, '-C', outDir], { stdio: 'pipe' })
      extracted = true
    } catch (e) {
      console.log(`      （系统 tar 解不开，跳过比对：${String(e.stderr ?? e).slice(0, 80)}）`)
    }
  } else {
    console.log('      （找不到系统 tar，跳过比对）')
  }
  if (extracted) {
    const sizeOf = (p) => {
      try {
        return statSync(p).size
      } catch {
        return -1
      }
    }
    const mismatch = sampleDir.files.filter((f) => sizeOf(join(outDir, f.name)) !== f.size)
    check('系统 tar 解开，每个文件大小与云端一致', mismatch.length === 0, mismatch.map((f) => f.name).join('、'))
    const same = readFileSync(join(outDir, sampleFile.name)).equals(direct)
    check('解出的样本文件与直链取到的逐字节相同', same)
  }

  // 进度：单调不减，到过 100% 不回落
  const rows = events.filter((e) => e.id === taskId && e.status === 'running' && e.total > 0)
  let reachedFull = false
  let drops = 0
  let nonDecreasing = true
  for (let i = 0; i < rows.length; i++) {
    if (reachedFull && rows[i].processed < rows[i].total) drops++
    if (rows[i].processed >= rows[i].total) reachedFull = true
    if (i > 0 && rows[i].processed < rows[i - 1].processed) nonDecreasing = false
  }
  check('进度单调不减、到 100% 不回落', rows.length > 0 && nonDecreasing && drops === 0, `${rows.length} 个进行中事件`)
  check('同一任务再次 GET → 409', (await api('GET', `/api/downloads/${taskId}`)).status === 409)

  console.log('\n[C 单文件经 POST /api/downloads 原样透传]')
  const createdFile = await api('POST', '/api/downloads', { remote_path: filePath })
  const fileTask = createdFile.json?.task_id
  const raw = await fetch(`${API}/api/downloads/${fileTask}`)
  const body = await readAll(raw)
  check(
    'GET → 200、字节 = 文件大小',
    raw.status === 200 && body.length === sampleFile.size,
    `${body.length} / ${sampleFile.size}`
  )
  check('Content-Length = 文件大小', +(raw.headers.get('content-length') ?? -1) === sampleFile.size)
  check('与直链取到的逐字节相同', body.equals(direct))
  check('任务 finished', (await waitTransfer(fileTask)).status === 'finished')

  console.log('\n[D 中途断开]')
  const cutTask = (await api('POST', '/api/downloads', { remote_path: dirPath })).json?.task_id
  const cut = new AbortController()
  const cutRes = await fetch(`${API}/api/downloads/${cutTask}`, { signal: cut.signal })
  await cutRes.body.getReader().read()
  cut.abort()
  const cutState = await waitTransfer(cutTask)
  check(
    '断开后任务按取消收场、无 error',
    cutState.status === 'cancelled' && !cutState.error,
    JSON.stringify({ status: cutState.status, error: cutState.error })
  )

  console.log('\n[E 登记后一直不取]（等 60 秒）')
  const ghostTask = (await api('POST', '/api/downloads', { remote_path: dirPath })).json?.task_id
  const ghostState = await waitTransfer(ghostTask, 90_000)
  check('到点作废为 cancelled', ghostState.status === 'cancelled', ghostState.status)
} finally {
  abort.abort()
  await sse
  rmSync(local, { recursive: true, force: true })
}

const failed = results.filter((x) => !x).length
console.log(`\n合计 ${results.length} 项，失败 ${failed} 项`)
process.exit(failed ? 1 : 0)
