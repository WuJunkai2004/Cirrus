import { http } from './client'
import type { SyncPlan, SyncPlanRequest } from './types'

export const syncApi = {
  /** 生成计划（后端存 state），返回 plan_id + actions */
  plan: (req: SyncPlanRequest) => http.post<SyncPlan>('/api/sync/plan', req),
  /** 后台执行，进度走 SSE（kind = sync，id = plan_id） */
  execute: (planId: string) => http.post<{ ok?: boolean }>('/api/sync/execute', { plan_id: planId }),
}
