import { http, enc } from './client'
import type { DownloadCreated } from './types'

export const downloadsApi = {
  /** 文件→临时盘，目录→递归下载后打包 zip；进度走 SSE */
  create: (remotePath: string) => http.post<DownloadCreated>('/api/downloads', { remote_path: remotePath }),
  /** 流式下发（Content-Disposition，Range 支持） */
  url: (taskId: string) => `/api/downloads/${enc(taskId)}`,
  cancel: (taskId: string) => http.del<{ ok?: boolean }>(`/api/downloads/${enc(taskId)}`),
}
