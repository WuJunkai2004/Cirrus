/**
 * 上传登记前的后台哈希 Worker：把 File 分块读进内存、流式算 SHA-256。
 * 内存只跟分块大小有关（同一时刻手里只有一个分块），几十 GB 的文件也不占大头；
 * 全部计算在 Worker 线程里，主线程只收进度消息。
 * 哈希用 hash-wasm（纯 WASM、MIT、base64 内嵌，无独立 .wasm 文件；非安全上下文也能用）。
 */
import { createSHA256 } from 'hash-wasm'
import type { IHasher } from 'hash-wasm'

/** 读盘分块：4 MiB。Worker 同一时刻只有一个分块在内存里 */
const CHUNK = 4 * 1024 * 1024
/** 进度上报的字节间隔：太密会刷爆主线程，太疏会让进度条发呆 */
const PROGRESS_STEP = 16 * 1024 * 1024

export type HashWorkerIn = { type: 'hash'; id: number; file: File } | { type: 'abort'; id: number }

export type HashWorkerOut =
  | { type: 'progress'; id: number; processed: number }
  | { type: 'done'; id: number; hash: string }
  | { type: 'aborted'; id: number }
  | { type: 'error'; id: number; message: string }

interface WorkerScope {
  postMessage(msg: HashWorkerOut): void
  onmessage: ((ev: MessageEvent<HashWorkerIn>) => void) | null
}

// 此文件跑在 Worker 线程，self 实际是 Worker 的全局作用域；项目带着 DOM 库，TS 把 self 推成
// Window，只是它的 postMessage / onmessage 结构上恰好满足 WorkerScope，直接赋值即可、无需断言。
const scope: WorkerScope = self

/** WASM 实例按 Worker 惰性建一个，文件之间 init() 复用；建失败就都按「无哈希」走原路径 */
let hasherPromise: Promise<IHasher> | null = null
function getHasher(): Promise<IHasher> {
  return (hasherPromise ??= createSHA256())
}

/** 当前在算的任务：abort 只认它（Worker 的消息队列在算完当前分块前收不到新消息） */
let current: { id: number; cancelled: boolean } | null = null

async function hashFile(id: number, file: File) {
  const job = { id, cancelled: false }
  current = job
  try {
    const hasher = await getHasher()
    hasher.init()
    let processed = 0
    let nextReport = 0
    for (let off = 0; off < file.size; off += CHUNK) {
      if (job.cancelled) {
        scope.postMessage({ type: 'aborted', id })
        return
      }
      const end = Math.min(off + CHUNK, file.size)
      const buf = await file.slice(off, end).arrayBuffer()
      if (job.cancelled) {
        scope.postMessage({ type: 'aborted', id })
        return
      }
      hasher.update(new Uint8Array(buf))
      processed = end
      if (processed >= nextReport) {
        nextReport = processed + PROGRESS_STEP
        scope.postMessage({ type: 'progress', id, processed })
      }
    }
    scope.postMessage({ type: 'done', id, hash: hasher.digest('hex') })
  } catch (e) {
    // 读不出来（权限 / 盘出错）或 WASM 起不来：这个文件省略哈希，后端对它退回落盘路径
    scope.postMessage({ type: 'error', id, message: e instanceof Error ? e.message : String(e) })
  } finally {
    if (current?.id === id) current = null
  }
}

scope.onmessage = (ev) => {
  const msg = ev.data
  if (msg.type === 'hash') void hashFile(msg.id, msg.file)
  else if (msg.type === 'abort' && current?.id === msg.id) current.cancelled = true
}
