import type { TransferView, TransferKind, TransferStatus } from './types'

export type SseState = 'connecting' | 'open' | 'error'

export interface SseHandlers {
  onEvent: (e: TransferView) => void
  onState: (s: SseState) => void
}

/** 契约里的取值（TransferKind / TransferStatus）：satisfies 绑住生成的枚举，写错 / 多写编译期就报；
 * 装进字符串 Set 是为了让 has 直接收 string（网络数据先到 string 这一层） */
const KINDS: ReadonlySet<string> = new Set(['upload', 'download', 'sync'] as const satisfies readonly TransferKind[])
const STATUSES: ReadonlySet<string> = new Set([
  'pending',
  'running',
  'finished',
  'failed',
  'cancelled',
] as const satisfies readonly TransferStatus[])

function isKind(v: string): v is TransferKind {
  return KINDS.has(v)
}

function isStatus(v: string): v is TransferStatus {
  return STATUSES.has(v)
}

/** 只警告一次：SSE 事件每 250ms 就可能来一条，取值不对时不能刷屏 */
let warnedKind = false
let warnedStatus = false

/**
 * 宽容解析 SSE JSON（字段缺失 / 类型不对时给默认值），产出完整的 TransferView。
 * kind / status 不在契约枚举里（后端版本更新发了新值）时丢弃整条事件并 console.warn
 * 一次——产出枚举外的值会让按枚举收紧的下游代码出乱子，旧的 'transfer' 兜底从未被后端发过。
 */
export function normalizeEvent(raw: unknown): TransferView | null {
  if (!raw || typeof raw !== 'object') return null
  const r = raw as Record<string, unknown>
  if (typeof r.id !== 'string') return null
  if (typeof r.kind !== 'string' || !isKind(r.kind)) {
    if (!warnedKind) {
      warnedKind = true
      console.warn(`忽略未知 kind 的传输事件：${String(r.kind)}`)
    }
    return null
  }
  if (typeof r.status !== 'string' || !isStatus(r.status)) {
    if (!warnedStatus) {
      warnedStatus = true
      console.warn(`忽略未知 status 的传输事件：${String(r.status)}`)
    }
    return null
  }
  const num = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? v : 0)
  const str = (v: unknown, fallback: string) => (typeof v === 'string' && v ? v : fallback)
  return {
    id: r.id,
    kind: r.kind,
    name: str(r.name, r.id),
    total: num(r.total),
    processed: num(r.processed),
    // 后端发的是已确认的字节数（不是布尔）
    confirmed: num(r.confirmed),
    status: r.status,
    error: typeof r.error === 'string' ? r.error : null,
    note: typeof r.note === 'string' && r.note ? r.note : null,
    target: str(r.target, ''),
    createdAt: num(r.createdAt),
  }
}

/**
 * 连接 /api/events（原生 EventSource，断线自动重连）。
 * 返回关闭函数。
 */
export function connectEvents(handlers: SseHandlers): () => void {
  let es: EventSource | null = null
  let closed = false

  const open = () => {
    if (closed) return
    es = new EventSource('/api/events')
    es.onopen = () => handlers.onState('open')
    es.onmessage = (ev: MessageEvent<string>) => {
      try {
        const e = normalizeEvent(JSON.parse(ev.data))
        if (e) handlers.onEvent(e)
      } catch {
        /* 忽略无法解析的心跳/非 JSON 消息 */
      }
    }
    es.onerror = () => handlers.onState('error') // EventSource 自带重连
  }

  open()
  return () => {
    closed = true
    es?.close()
    handlers.onState('error')
  }
}
