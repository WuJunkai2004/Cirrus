import { http, enc, type HttpOpts } from './client'
import type {
  CopyRequest,
  DeleteRequest,
  FileListResult,
  MoveRequest,
  OkResult,
  PathRequest,
  RenameRequest,
} from './types'

const PAGE_SIZE = 500

async function listAll(path: string): Promise<FileListResult['items']> {
  const first = await http.get<FileListResult>(`/api/files/list?path=${enc(path)}&page=1&page_size=${PAGE_SIZE}`)
  const items = [...first.items]
  let page = 1
  while (items.length < first.total && page < 50) {
    page += 1
    const next = await http.get<FileListResult>(`/api/files/list?path=${enc(path)}&page=${page}&page_size=${PAGE_SIZE}`)
    if (!next.items.length) break
    items.push(...next.items)
  }
  return items
}

export const filesApi = {
  /** 拉取目录全部条目（自动翻页） */
  listAll,
  listPage: (path: string, page = 1, pageSize = PAGE_SIZE) =>
    http.get<FileListResult>(`/api/files/list?path=${enc(path)}&page=${page}&page_size=${pageSize}`),
  /** mkdir_all 语义 */
  mkdir: (path: string) => http.post<OkResult, PathRequest>('/api/files/mkdir', { path }),
  rename: (source: string, targetName: string, force = false) =>
    http.post<OkResult, RenameRequest>('/api/files/rename', { source, target_name: targetName, force }),
  move: (sources: string[], targetDir: string) =>
    http.post<OkResult, MoveRequest>('/api/files/move', { sources, target_dir: targetDir }),
  copy: (sources: string[], targetDir: string, allowFileConflict = false) =>
    http.post<OkResult, CopyRequest>('/api/files/copy', {
      sources,
      target_dir: targetDir,
      allow_file_conflict: allowFileConflict,
    }),
  /** 移入云盘回收站；批量删除带 silent：失败不逐条弹 toast，由调用方汇总展示 */
  delete: (path: string, recursive = true, opts?: HttpOpts) =>
    http.post<OkResult, DeleteRequest>('/api/files/delete', { path, recursive }, opts),
}
