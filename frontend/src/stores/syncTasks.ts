import { defineStore } from 'pinia'
import { watch } from 'vue'
import { syncApi } from '../api/sync'
import type { SyncPlan, SyncRunRecord, SyncTaskDefInput, SyncTaskView } from '../api/types'
import { useTransferStore } from './transfer'

/** 已见过的 kind=sync 传输任务是否处于终态（观察「上次结果」变化用） */
const terminalSeen = new Map<string, boolean>()
let watcherReady = false
let reloadTimer: number | undefined

export const useSyncTasksStore = defineStore('syncTasks', {
  state: () => ({
    tasks: [] as SyncTaskView[],
    loading: false,
    /** 同步任务 id → 最近一次 run / execute 返回的传输任务 id（卡片进度按它取） */
    activeRuns: {} as Record<string, string>,
  }),
  actions: {
    async load() {
      this.ensureWatcher()
      this.loading = true
      try {
        const list = await syncApi.listTasks()
        this.tasks = list.tasks
        // 以视图为准同步进度映射：定时 / 文件夹变化自动触发的运行只有视图里带 task_id
        for (const t of list.tasks) {
          if (t.run_task_id) this.activeRuns[t.id] = t.run_task_id
          else delete this.activeRuns[t.id]
        }
      } catch {
        /* toast 已由 client 处理 */
      } finally {
        this.loading = false
      }
    },

    /** 局部更新（create / update 返回的任务视图） */
    upsert(view: SyncTaskView) {
      const i = this.tasks.findIndex((t) => t.id === view.id)
      if (i >= 0) this.tasks[i] = view
      else this.tasks.push(view)
    },

    async create(def: SyncTaskDefInput): Promise<SyncTaskView | null> {
      try {
        const { task } = await syncApi.createTask(def)
        this.upsert(task)
        return task
      } catch {
        /* 校验失败 400，原因已由 client 弹 toast */
        return null
      }
    },

    async update(id: string, def: SyncTaskDefInput): Promise<SyncTaskView | null> {
      try {
        const { task } = await syncApi.updateTask({ id, ...def })
        this.upsert(task)
        return task
      } catch {
        return null
      }
    },

    async remove(id: string): Promise<boolean> {
      try {
        await syncApi.deleteTask({ id })
        this.tasks = this.tasks.filter((t) => t.id !== id)
        delete this.activeRuns[id]
        return true
      } catch {
        return false
      }
    },

    /** 立即同步；返回传输任务 id，进度走 SSE */
    async run(id: string): Promise<string | null> {
      try {
        const r = await syncApi.runTask({ id })
        if (r.task_id) this.activeRuns[id] = r.task_id
        void this.load()
        return r.task_id ?? null
      } catch {
        return null
      }
    },

    /** 按任务配置只读生成计划（不动两端） */
    async preview(id: string): Promise<SyncPlan | null> {
      try {
        return await syncApi.previewTask({ id })
      } catch {
        return null
      }
    },

    /** 运行历史（新 → 旧）；失败时返回空数组（toast 已由 client 处理） */
    async history(id: string): Promise<SyncRunRecord[]> {
      try {
        return (await syncApi.listRuns(id)).runs
      } catch {
        return []
      }
    },

    /** 执行某个预览计划；返回传输任务 id，进度走 SSE */
    async executePlan(id: string, planId: string): Promise<string | null> {
      try {
        const r = await syncApi.executeTaskPlan({ id, plan_id: planId })
        if (r.task_id) this.activeRuns[id] = r.task_id
        void this.load()
        return r.task_id ?? null
      } catch {
        return null
      }
    },

    /** 观察 transfer store：kind=sync 的任务进入终态后刷新列表（拿新的上次结果） */
    ensureWatcher() {
      if (watcherReady) return
      watcherReady = true
      const transfer = useTransferStore()
      watch(
        () =>
          transfer.tasks
            .filter((t) => t.kind === 'sync')
            .map((t) => `${t.id}:${t.done || t.failed || t.cancelled ? 1 : 0}`)
            .join(','),
        () => {
          let changed = false
          for (const t of transfer.tasks) {
            if (t.kind !== 'sync') continue
            const terminal = t.done || t.failed || t.cancelled
            const prev = terminalSeen.get(t.id)
            terminalSeen.set(t.id, terminal)
            if (terminal && prev === false) changed = true
          }
          if (changed) this.scheduleReload()
        }
      )
    },

    /** 终态事件后稍等片刻（后端落上次结果）再刷新，连续事件合并 */
    scheduleReload() {
      if (reloadTimer !== undefined) window.clearTimeout(reloadTimer)
      reloadTimer = window.setTimeout(() => {
        reloadTimer = undefined
        void this.load()
      }, 500)
    },
  },
})
