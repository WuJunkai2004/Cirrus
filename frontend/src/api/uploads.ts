import { ApiError, http } from './client'

export interface UploadEntry {
  file: File
  /** 文件夹拖拽时的相对路径（作为 multipart filename 传给后端） */
  relPath?: string
}

/** 条目的相对路径：文件夹拖拽时带子目录，也就是后端清单里的名字 */
export function relPathOf(e: UploadEntry): string {
  return e.relPath ?? e.file.name
}

/** `POST /api/upload/begin` 的响应 */
export interface UploadPlan {
  /** 后台任务 id；整批都已在云端（全部跳过）时为 null */
  task_id: string | null
  /** 任务名（任务行用） */
  name: string | null
  /** 不用再发的条目：云端已有同名同大小的文件（上次传上去的） */
  skip: string[]
}

/** 登记接口的原始响应体：出错时是 `{ code, message }` */
type BeginBody = Partial<UploadPlan> & { code?: number | string; message?: string }

export interface UploadFailure extends Error {
  status: number
}

function failure(status: number, message: string): UploadFailure {
  return Object.assign(new Error(message), { status }) as UploadFailure
}

/**
 * 登记一次浏览器上传（第一步）：交清单（相对路径 + 大小 + 可选 sha256），后端对着云端预检——
 * 同名同大小的跳过（中断后重新拖入即续传），同名不同大小的 409——并建好任务。
 * sha256 是浏览器流式算好的文件哈希（hashEntries）：带了的条目后端直接把数据流传上云端、
 * 不落盘，云端还能按哈希秒传；缺了的条目（算不出来 / 被取消）后端退回落盘路径。
 * 不经 http：409 交给调用方走「覆盖」交互，404（旧后端没有这个接口）由调用方退回
 * 一次请求整批上传的老流程，都不该弹全局提示。
 */
export async function beginUpload(
  remoteDir: string,
  entries: UploadEntry[],
  force: boolean,
  sha256?: Map<string, string>
): Promise<UploadPlan> {
  let res: Response
  try {
    res = await fetch('/api/upload/begin', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        path: remoteDir,
        force,
        files: entries.map((e) => {
          const item: { name: string; size: number; sha256?: string } = {
            name: relPathOf(e),
            size: e.file.size,
          }
          const hash = sha256?.get(relPathOf(e))
          if (hash) item.sha256 = hash
          return item
        }),
      }),
    })
  } catch {
    throw new ApiError(0, 'network', '网络错误，上传失败')
  }
  let body: BeginBody | null = null
  try {
    body = (await res.json()) as BeginBody
  } catch {
    /* 非 JSON */
  }
  if (!res.ok) {
    throw new ApiError(res.status, body?.code ?? res.status, body?.message || `上传失败（HTTP ${res.status}）`)
  }
  if (!body || !Array.isArray(body.skip)) {
    throw new ApiError(res.status, 'bad_response', '上传登记失败：后端返回的内容不对')
  }
  return {
    task_id: typeof body.task_id === 'string' ? body.task_id : null,
    name: typeof body.name === 'string' ? body.name : null,
    skip: body.skip.filter((name): name is string => typeof name === 'string'),
  }
}

/**
 * multipart 上传：字段 path（远程目录）/ force + 文件 parts。
 * 文件夹递归时以 relPath 作为 multipart filename 传给后端。
 * XHR 以获得 upload.onprogress；后端转发云端的进度由 SSE 接管。
 * 返回响应里的 task_id（云端上传的后台任务），旧后端没有时为 null。
 * `task` 给了就是先经 beginUpload 登记过的任务：数据流式发给它（`?task=`），后端边收边传。
 */
export function uploadMultipart(
  remoteDir: string,
  entries: UploadEntry[],
  force: boolean,
  onProgress?: (loaded: number, total: number) => void,
  task: string | null = null
): Promise<string | null> {
  return new Promise((resolve, reject) => {
    const fd = new FormData()
    fd.append('path', remoteDir)
    fd.append('force', force ? 'true' : 'false')
    for (const e of entries) fd.append('files', e.file, relPathOf(e))

    const xhr = new XMLHttpRequest()
    xhr.open('POST', task ? `/api/upload?task=${encodeURIComponent(task)}` : '/api/upload')
    xhr.upload.onprogress = (ev) => {
      if (ev.lengthComputable) onProgress?.(ev.loaded, ev.total)
    }
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) {
        let taskId: string | null = null
        try {
          const body = JSON.parse(xhr.responseText) as Record<string, unknown>
          if (typeof body.task_id === 'string' && body.task_id) taskId = body.task_id
        } catch {
          /* 旧后端可能不返回 JSON，按无 task_id 处理 */
        }
        resolve(taskId)
        return
      }
      let message = `上传失败（HTTP ${xhr.status}）`
      let code: number | string = xhr.status
      try {
        const body = JSON.parse(xhr.responseText) as Record<string, unknown>
        if (typeof body.message === 'string' && body.message) message = body.message
        if ('code' in body) code = body.code as number | string
      } catch {
        /* 保留默认消息 */
      }
      const err = failure(xhr.status, message) as UploadFailure & { code: number | string }
      err.code = code
      reject(err)
    }
    xhr.onerror = () => reject(failure(0, '网络错误，上传失败'))
    xhr.onabort = () => reject(failure(0, '上传已取消'))
    xhr.send(fd)
  })
}

/** 后端直读本机文件上传（需 UI 显式确认）。返回后台任务的 task_id，旧后端没有时为空 */
export function uploadLocal(localPath: string, remoteDir: string, force = false) {
  return http.post<{ ok?: boolean; task_id?: string }>('/api/upload/local', {
    local_path: localPath,
    remote_dir: remoteDir,
    force,
  })
}
