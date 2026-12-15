import { http, enc } from './client'
import type { RecycleList, RecycleMutationResult } from './types'

export const recycleApi = {
  /** 拉取回收站的一页；cursor 传上一页返回的 next_cursor（首页不传），limit 默认 100、上限 100（云端限制） */
  list: (cursor?: string, limit?: number) => {
    const qs: string[] = []
    if (cursor) qs.push(`cursor=${enc(cursor)}`)
    if (limit != null) qs.push(`limit=${limit}`)
    return http.get<RecycleList>(`/api/recycle${qs.length ? `?${qs.join('&')}` : ''}`)
  },
  /** 还原到删除前的原位置（后端转后台任务时进度走 SSE） */
  restore: (ids: string[]) => http.post<RecycleMutationResult>('/api/recycle/restore', { ids }),
  /** 彻底删除（不可恢复）；后端单次最多 100 个 */
  delete: (ids: string[]) => http.post<RecycleMutationResult>('/api/recycle/delete', { ids }),
}
