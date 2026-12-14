import { http } from './client'

export interface UploadEntry {
  file: File
  /** 文件夹拖拽时的相对路径（作为 multipart filename 传给后端） */
  relPath?: string
}

export interface UploadFailure extends Error {
  status: number
}

function failure(status: number, message: string): UploadFailure {
  return Object.assign(new Error(message), { status }) as UploadFailure
}

/**
 * multipart 上传：字段 path（远程目录）/ force + 文件 parts。
 * 文件夹递归时以 relPath 作为 multipart filename 传给后端。
 * XHR 以获得 upload.onprogress；后端转发云端的进度由 SSE 接管。
 */
export function uploadMultipart(
  remoteDir: string,
  entries: UploadEntry[],
  force: boolean,
  onProgress?: (loaded: number, total: number) => void,
): Promise<void> {
  return new Promise((resolve, reject) => {
    const fd = new FormData()
    fd.append('path', remoteDir)
    fd.append('force', force ? 'true' : 'false')
    for (const e of entries) fd.append('files', e.file, e.relPath ?? e.file.name)

    const xhr = new XMLHttpRequest()
    xhr.open('POST', '/api/upload')
    xhr.upload.onprogress = (ev) => {
      if (ev.lengthComputable) onProgress?.(ev.loaded, ev.total)
    }
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve()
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

/** 后端直读本机文件上传（需 UI 显式确认） */
export function uploadLocal(localPath: string, remoteDir: string, force = false) {
  return http.post<{ ok?: boolean }>('/api/upload/local', {
    local_path: localPath,
    remote_dir: remoteDir,
    force,
  })
}
