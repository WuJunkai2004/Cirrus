// 一次性端到端：目录下载的进度是否单调（改 vendor/cloud139 的 download.rs、api/downloads.rs、progress.rs 后跑）
// 对云端只读；下载到本机临时目录，结束清理。
// 前置：调试服务运行在 13900 且已登录，`CIRRUS_DIR`（默认 /手机图片）下有 3 个以上直属文件的目录。
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const ROOT = process.env.CIRRUS_DIR ?? '/手机图片'
const MIB = 1024 * 1024
const TERMINAL = ['finished', 'failed', 'cancelled']
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const results = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}
const list = async (dir) => {
  const res = await fetch(`${API}/api/files/list?path=${encodeURIComponent(dir)}&page=1&page_size=500`)
  return (await res.json()).items ?? []
}

// 选样本：3 个以上直属文件（不含子目录）、总量 0.5~80 MiB 的目录里最小的一个
let sample = null
for (const d of (await list(ROOT)).filter((i) => i.kind === 'dir').slice(0, 15)) {
  const items = await list(`${ROOT}/${d.name}`)
  const files = items.filter((i) => i.kind === 'file')
  const bytes = files.reduce((s, f) => s + (f.size ?? 0), 0)
  const ok = files.length >= 3 && files.length === items.length && bytes >= 500_000 && bytes <= 80 * MIB
  if (ok && (!sample || bytes < sample.bytes)) sample = { name: d.name, files: files.length, bytes }
}
if (!sample) {
  console.log(`${ROOT} 下没有 3 个以上直属文件、0.5~80 MiB 的目录，无法取样`)
  process.exit(1)
}
console.log(`样本：${ROOT}/${sample.name}（${sample.files} 个文件，${(sample.bytes / MIB).toFixed(2)} MiB）`)

// SSE：收下全部任务快照，事后按任务 id 过滤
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
await sleep(600)

const local = mkdtempSync(join(tmpdir(), 'cirrus-dl-progress-'))
try {
  const t0 = Date.now()
  const res = await fetch(`${API}/api/downloads/local`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ paths: [`${ROOT}/${sample.name}`], local_dir: local, overwrite: false }),
    signal: AbortSignal.timeout(30_000),
  })
  const { task_id: taskId } = await res.json()
  check('创建任务 → 200 + task_id', res.status === 200 && typeof taskId === 'string', String(res.status))

  let last
  while (Date.now() - t0 < 300_000) {
    last = events.find((e) => e.id === taskId && TERMINAL.includes(e.status))
    if (last) break
    await sleep(200)
  }

  // 连续相同的快照只留一条
  const seen = new Set()
  const rows = events
    .filter((e) => e.id === taskId)
    .filter((e) => {
      const key = `${e.processed}|${e.total}|${e.status}`
      return seen.has(key) ? false : seen.add(key)
    })
  console.log('\n   时刻   已传(MiB)  总量(MiB)   进度  状态')
  for (const e of rows) {
    const pct = e.total > 0 ? `${((e.processed / e.total) * 100).toFixed(1).padStart(5)}%` : '    — '
    console.log(
      `${String(e.at - t0).padStart(6)}ms  ${(e.processed / MIB).toFixed(2).padStart(9)}  ${(e.total / MIB).toFixed(2).padStart(9)}  ${pct}  ${e.status}`
    )
  }
  console.log()

  const running = rows.filter((e) => e.total > 0 && !TERMINAL.includes(e.status))
  // 「回落」= 到过 100% 之后又低于 100%。最后一个文件下完那一下的 100% 是真实的，不算。
  let reachedFull = false
  let bounces = 0
  running.forEach((e) => {
    if (reachedFull && e.processed < e.total) bounces++
    if (e.processed >= e.total) reachedFull = true
  })

  check('任务成功', last?.status === 'finished', `${last?.status ?? '超时'}${last?.error ? ' ' + last.error : ''}`)
  check(
    '总量从第一个事件起就是整个目录的大小',
    running.length > 0 && running[0].total === last?.total && last?.total > 0,
    running.length ? `首个 ${running[0].total} / 最终 ${last?.total}` : '没有带字节数的进行中事件'
  )
  check('进度到过 100% 后没有回落', bounces === 0, `回落 ${bounces} 次`)
  check(
    '已传字节单调不减',
    running.every((e, i) => i === 0 || e.processed >= running[i - 1].processed)
  )
} finally {
  abort.abort()
  await sse
  rmSync(local, { recursive: true, force: true })
}

const failed = results.filter((x) => !x).length
console.log(`\n合计 ${results.length} 项，失败 ${failed} 项`)
process.exit(failed ? 1 : 0)
