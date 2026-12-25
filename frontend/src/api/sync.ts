import { http } from './client'
import type {
  ExecuteRequest,
  IdRequest,
  OkResult,
  SyncExecuteRequest,
  SyncPlan,
  SyncPlanRequest,
  SyncRunList,
  SyncTaskDef,
  SyncTaskDefInput,
  SyncTaskList,
  SyncTaskUpdateRequest,
  SyncTaskViewResult,
  TaskIdResult,
} from './types'

export const syncApi = {
  // ---------- 一次性同步 ----------
  /** 生成计划（后端存 state），返回 plan_id + actions */
  plan: (req: SyncPlanRequest) => http.post<SyncPlan, SyncPlanRequest>('/api/sync/plan', req),
  /** 后台执行，进度走 SSE（kind = sync） */
  execute: (planId: string) => http.post<TaskIdResult, SyncExecuteRequest>('/api/sync/execute', { plan_id: planId }),

  // ---------- 同步任务 ----------
  listTasks: () => http.get<SyncTaskList>('/api/sync/tasks'),
  /** 校验失败 400，原因在 message */
  createTask: (def: SyncTaskDefInput) => http.post<SyncTaskViewResult, SyncTaskDef>('/api/sync/tasks', def),
  updateTask: (body: SyncTaskUpdateRequest) =>
    http.post<SyncTaskViewResult, SyncTaskUpdateRequest>('/api/sync/tasks/update', body),
  deleteTask: (body: IdRequest) => http.post<OkResult, IdRequest>('/api/sync/tasks/delete', body),
  /** 立即同步（手动执行：任务开了镜像就会删除）；返回传输任务 id，进度走 SSE */
  runTask: (body: IdRequest) => http.post<TaskIdResult, IdRequest>('/api/sync/tasks/run', body),
  /** 运行历史（新 → 旧） */
  listRuns: (id: string, limit = 100) => http.get<SyncRunList>(`/api/sync/tasks/${id}/runs?limit=${limit}`),
  /** 按任务配置生成计划（只读，不动两端） */
  previewTask: (body: IdRequest) => http.post<SyncPlan, IdRequest>('/api/sync/tasks/preview', body),
  /** 执行预览的计划，结果记入任务的上次运行 */
  executeTaskPlan: (body: ExecuteRequest) => http.post<TaskIdResult, ExecuteRequest>('/api/sync/tasks/execute', body),
}
