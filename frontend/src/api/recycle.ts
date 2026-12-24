import { http, enc, type HttpOpts } from './client'
import type { RecycleIdsRequest, RecycleList, RecycleMutationResult } from './types'

export const recycleApi = {
  /** 拉取回收站的一页；cursor 传上一页返回的 next_cursor（首页不传），limit 默认 100、上限 100（云端限制） */
  list: (cursor?: string, limit?: number) => {
    const qs: string[] = []
    if (cursor) qs.push(`cursor=${enc(cursor)}`)
    if (limit != null) qs.push(`limit=${limit}`)
    return http.get<RecycleList>(`/api/recycle${qs.length ? `?${qs.join('&')}` : ''}`)
  },
  /** 还原到删除前的原位置（后端转后台任务时进度走 SSE）；silent：批量操作的失败汇总在调用方 */
  restore: (ids: string[], opts?: HttpOpts) =>
    http.post<RecycleMutationResult, RecycleIdsRequest>('/api/recycle/restore', { ids }, opts),
  /** 彻底删除（不可恢复）；后端单次最多 100 个；silent 同上 */
  delete: (ids: string[], opts?: HttpOpts) =>
    http.post<RecycleMutationResult, RecycleIdsRequest>('/api/recycle/delete', { ids }, opts),
}
