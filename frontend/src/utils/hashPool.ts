/**
 * 文件哈希的 Worker 池：一批文件摊到几个 Worker 上并行算（单个文件只归一个 Worker，
 * 排队按空闲领取，避免大文件全压在同一个 Worker 上）；进度按字节聚合上报；可随时取消。
 * 总内存 ≈ Worker 数 × 一个分块，与文件大小无关。
 */
import HashWorker from '../workers/hashWorker?worker'
import type { HashWorkerOut } from '../workers/hashWorker'

export interface HashItem {
  /** 结果表里的键（上传清单里用相对路径） */
  key: string
  file: File
}

export interface HashOutcome {
  /** 算出的哈希（64 位小写十六进制）；读不出来 / 算不出的文件不在表里 */
  hashes: Map<string, string>
  /** 被取消：调用方不要再发起登记 */
  cancelled: boolean
}

/** Worker 数：留一个核给主线程，最多 4 个（再多对顺序读没帮助，内存也会涨） */
function workerCount(): number {
  const cores = navigator.hardwareConcurrency || 2
  return Math.max(1, Math.min(4, cores - 1))
}

export interface HashJob {
  result: Promise<HashOutcome>
  /** 取消：停掉在算的文件、不再派新文件；result 会以 cancelled = true 收尾 */
  cancel: () => void
}

export function hashEntries(items: HashItem[], onProgress?: (processed: number) => void): HashJob {
  const hashes = new Map<string, string>()
  let cancelled = false
  let finished = false
  let nextId = 0
  const queue = [...items]
  const keyById = new Map<number, string>()
  const sizeById = new Map<number, number>()
  /** 每个文件的已算字节（派发时记 0，进度消息更新，收尾按整文件记） */
  const bytesById = new Map<number, number>()
  /** 收尾了（有终态消息 / 没派出去就作废）的文件数：等它齐了整批才算完 */
  const settled = new Set<number>()
  const inflight = new Map<number, Worker>()
  const workers: Worker[] = []
  let lastReport = 0

  let settle: (o: HashOutcome) => void
  const result = new Promise<HashOutcome>((r) => (settle = r))

  const report = (force = false) => {
    if (!onProgress) return
    const now = Date.now()
    if (!force && now - lastReport < 80) return
    lastReport = now
    let sum = 0
    for (const v of bytesById.values()) sum += v
    onProgress(sum)
  }

  const finish = () => {
    if (finished) return
    finished = true
    report(true)
    for (const w of workers) w.terminate()
    settle({ hashes, cancelled })
  }

  const checkAll = () => {
    if (settled.size >= items.length) finish()
  }

  const pump = (w: Worker) => {
    if (cancelled) return
    const item = queue.shift()
    if (!item) return
    const id = nextId++
    keyById.set(id, item.key)
    sizeById.set(id, item.file.size)
    bytesById.set(id, 0)
    inflight.set(id, w)
    w.postMessage({ type: 'hash', id, file: item.file })
  }

  const onMessage = (w: Worker, ev: MessageEvent<HashWorkerOut>) => {
    const m = ev.data
    if (m.type === 'progress') {
      bytesById.set(m.id, m.processed)
      report()
      return
    }
    inflight.delete(m.id)
    if (m.type === 'done') {
      bytesById.set(m.id, sizeById.get(m.id) ?? 0)
      const key = keyById.get(m.id)
      if (key) hashes.set(key, m.hash)
    } else {
      // 算不出（读盘失败）或被取消：都按整文件收尾记进度，上传不受影响
      bytesById.set(m.id, sizeById.get(m.id) ?? 0)
      if (m.type === 'error' && import.meta.env.DEV)
        console.warn('[上传] 文件哈希失败，将省略 sha256：', keyById.get(m.id), m.message)
    }
    settled.add(m.id)
    pump(w)
    checkAll()
  }

  /** 没派出去的队列项按「已收尾（无哈希）」记上——取消 / 全体 Worker 失效时用，否则永远等不齐 */
  const settleQueue = () => {
    for (const item of queue) {
      const id = nextId++
      keyById.set(id, item.key)
      sizeById.set(id, item.file.size)
      bytesById.set(id, 0)
      settled.add(id)
    }
    queue.length = 0
  }

  const count = Math.min(workerCount(), Math.max(1, items.length))
  const dead = new Set<Worker>()
  for (let i = 0; i < count; i++) {
    const w = new HashWorker()
    w.onmessage = (ev) => onMessage(w, ev)
    // Worker 出意外（加载失败 / 崩溃）：它的在途任务按「算不出」收尾；队列里剩下的活由
    // 其余 Worker 领取。全体失效就把整批按「无哈希」收尾——上传退回原路径，不卡住
    w.onerror = () => {
      if (dead.has(w) || finished) return
      dead.add(w)
      for (const [id, ow] of [...inflight]) {
        if (ow !== w) continue
        inflight.delete(id)
        bytesById.set(id, sizeById.get(id) ?? 0)
        settled.add(id)
      }
      if (dead.size === workers.length) settleQueue()
      checkAll()
    }
    workers.push(w)
    pump(w)
  }
  checkAll()

  return {
    result,
    cancel: () => {
      if (finished) return
      cancelled = true
      settleQueue()
      for (const [id, w] of inflight) w.postMessage({ type: 'abort', id })
      checkAll()
    },
  }
}
