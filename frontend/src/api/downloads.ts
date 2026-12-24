import { http, enc } from './client'
import type { CreateDownloadRequest, IdRequest, LocalDownloadRequest, OkResult, TaskIdResult } from './types'

export const downloadsApi = {
  /** 目录下载：建任务后浏览器立即连 GET url 取流，后端边拉云端边打包边下发（进度走 SSE） */
  create: (remotePath: string) =>
    http.post<TaskIdResult, CreateDownloadRequest>('/api/downloads', { remote_path: remotePath }),
  /** 目录任务的流式下发地址（Content-Disposition） */
  url: (taskId: string) => `/api/downloads/${enc(taskId)}`,
  /** 单文件下载：先拿对象存储的预签名直链 {url}，再让浏览器直连（后端不中转、不产生任务行） */
  fileUrl: (remotePath: string) => `/api/files/download?path=${enc(remotePath)}`,
  cancel: (body: IdRequest) => http.post<OkResult, IdRequest>('/api/downloads/cancel', body),
  /** 下载到本机文件夹（目录保持目录结构，不打包）；进度走 SSE */
  local: (body: LocalDownloadRequest) => http.post<TaskIdResult, LocalDownloadRequest>('/api/downloads/local', body),
}
