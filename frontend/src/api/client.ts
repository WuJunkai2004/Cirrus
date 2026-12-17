import { useToastStore } from '../stores/toast'

/** 后端错误统一 `{ code, message }`；网络层错误 status = 0 */
export class ApiError extends Error {
  readonly status: number
  readonly code: number | string

  constructor(status: number, code: number | string, message: string) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
  }

  get isConflict(): boolean {
    return this.status === 409 || this.code === 'conflict' || this.code === 409
  }
}

export function enc(s: string): string {
  return encodeURIComponent(s)
}

async function parseErrorBody(res: Response): Promise<ApiError> {
  let code: number | string = res.status
  let message = res.statusText || `请求失败（HTTP ${res.status}）`
  try {
    const body = (await res.json()) as Record<string, unknown>
    if (body && typeof body === 'object') {
      if (typeof body.message === 'string' && body.message) message = body.message
      else if (typeof body.error === 'string' && body.error) message = body.error
      if ('code' in body) code = body.code as number | string
    }
  } catch {
    /* 非 JSON 错误体，保留默认消息 */
  }
  return new ApiError(res.status, code, message)
}

/** 在途 API 请求数：供前端自更新判断「有请求没跑完，先别重载」 */
let inFlight = 0

/** 当前在途的 API 请求数（SSE 与图片加载不经过 http，不计入） */
export function apiInFlight(): number {
  return inFlight
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  inFlight += 1
  try {
    let res: Response
    try {
      res = await fetch(path, init)
    } catch {
      const msg = '网络请求失败：无法连接到 Cirrus 后端'
      useToastStore().error(msg)
      throw new ApiError(0, 'network', msg)
    }
    if (!res.ok) {
      const err = await parseErrorBody(res)
      // 409 冲突由调用方走「覆盖重试」交互，不弹全局 toast
      if (!err.isConflict) useToastStore().error(err.message)
      throw err
    }
    if (res.status === 204) return undefined as T
    const ct = res.headers.get('content-type') ?? ''
    if (!ct.includes('json')) return (await res.text()) as unknown as T
    return (await res.json()) as T
  } finally {
    inFlight -= 1
  }
}

export const http = {
  get: <T>(path: string) => request<T>(path),
  post: <T>(path: string, body?: unknown) =>
    request<T>(path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    }),
  put: <T>(path: string, body?: unknown) =>
    request<T>(path, {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    }),
  del: <T>(path: string) => request<T>(path, { method: 'DELETE' }),
}
