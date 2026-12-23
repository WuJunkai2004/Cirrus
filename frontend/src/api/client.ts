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

/** 单个请求的附加选项 */
export interface HttpOpts {
  /** 本请求不弹全局错误 toast（批量操作由调用方汇总展示，避免失败多时 toast 风暴） */
  silent?: boolean
}

/** 在途 API 请求数：供前端自更新判断「有请求没跑完，先别重载」 */
let inFlight = 0

/** 当前在途的 API 请求数（SSE 与图片加载不经过 http，不计入） */
export function apiInFlight(): number {
  return inFlight
}

async function request<T>(path: string, init?: RequestInit, opts?: HttpOpts): Promise<T> {
  inFlight += 1
  try {
    let res: Response
    try {
      res = await fetch(path, init)
    } catch {
      const msg = '网络请求失败：无法连接到 Cirrus 后端'
      if (!opts?.silent) useToastStore().error(msg)
      throw new ApiError(0, 'network', msg)
    }
    if (!res.ok) {
      const err = await parseErrorBody(res)
      // 409 冲突由调用方走「覆盖重试」交互，不弹全局 toast
      if (!err.isConflict && !opts?.silent) useToastStore().error(err.message)
      throw err
    }
    if (res.status === 204) return undefined as T
    const ct = res.headers.get('content-type') ?? ''
    if (!ct.includes('json')) {
      // 经 http 调用的接口全部回 JSON（图片 / 文件流 / 预览 / 上传都不走 http）：
      // 拿到别的类型说明响应不对，按错误抛出，不把响应文本硬当成结果
      const msg = '响应不是 JSON'
      if (!opts?.silent) useToastStore().error(msg)
      throw new ApiError(res.status, 'bad_response', msg)
    }
    return (await res.json()) as T
  } finally {
    inFlight -= 1
  }
}

export const http = {
  get: <T>(path: string, opts?: HttpOpts) => request<T>(path, undefined, opts),
  /** B 显式标注成生成的请求 DTO 才受检；不带请求体的调用不标（B 缺省 never，传了就报错） */
  post: <T, B = never>(path: string, body?: B, opts?: HttpOpts) =>
    request<T>(
      path,
      {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: body === undefined ? undefined : JSON.stringify(body),
      },
      opts
    ),
  put: <T, B = never>(path: string, body?: B, opts?: HttpOpts) =>
    request<T>(
      path,
      {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: body === undefined ? undefined : JSON.stringify(body),
      },
      opts
    ),
  del: <T>(path: string, opts?: HttpOpts) => request<T>(path, { method: 'DELETE' }, opts),
}
