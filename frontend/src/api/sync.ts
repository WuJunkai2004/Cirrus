import { http, enc } from './client'
import type {
  ExecuteRequest,
  OkResult,
  SyncExecuteRequest,
  SyncPlan,
  SyncPlanRequest,
  SyncTaskDef,
  SyncTaskDefInput,
  SyncTaskList,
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
  updateTask: (id: string, def: SyncTaskDefInput) =>
    http.put<SyncTaskViewResult, SyncTaskDef>(`/api/sync/tasks/${enc(id)}`, def),
  deleteTask: (id: string) => http.del<OkResult>(`/api/sync/tasks/${enc(id)}`),
  /** 立即同步（手动执行：任务开了镜像就会删除）；返回传输任务 id，进度走 SSE */
  runTask: (id: string) => http.post<TaskIdResult>(`/api/sync/tasks/${enc(id)}/run`),
  /** 按任务配置生成计划（只读，不动两端） */
  previewTask: (id: string) => http.post<SyncPlan>(`/api/sync/tasks/${enc(id)}/preview`),
  /** 执行预览的计划，结果记入任务的上次运行 */
  executeTaskPlan: (id: string, planId: string) =>
    http.post<TaskIdResult, ExecuteRequest>(`/api/sync/tasks/${enc(id)}/execute`, { plan_id: planId }),
}
