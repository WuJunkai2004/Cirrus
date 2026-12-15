import type { TransferEvent } from './types'

export type SseState = 'connecting' | 'open' | 'error'

export interface SseHandlers {
  onEvent: (e: TransferEvent) => void
  onState: (s: SseState) => void
}

/** 宽容解析 SSE JSON（字段缺失时给默认值） */
export function normalizeEvent(raw: unknown): TransferEvent | null {
  if (!raw || typeof raw !== 'object') return null
  const r = raw as Record<string, unknown>
  if (typeof r.id !== 'string') return null
  const num = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? v : 0)
  const str = (v: unknown, fallback: string) => (typeof v === 'string' && v ? v : fallback)
  return {
    id: r.id,
    kind: str(r.kind, 'transfer'),
    name: str(r.name, r.id),
    total: num(r.total),
    processed: num(r.processed),
    confirmed: r.confirmed === true,
    status: str(r.status, 'running'),
    error: typeof r.error === 'string' ? r.error : null,
    note: typeof r.note === 'string' && r.note ? r.note : null,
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
