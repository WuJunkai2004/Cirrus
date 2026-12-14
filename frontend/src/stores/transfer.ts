import { defineStore } from 'pinia'
import { downloadsApi } from '../api/downloads'
import { connectEvents, type SseState } from '../api/sse'
import { transfersApi } from '../api/transfers'
import type { TransferEvent } from '../api/types'
import { uid } from '../utils/format'
import { useToastStore } from './toast'

const DONE = new Set(['completed', 'done', 'finished', 'success', 'ok'])
const FAILED = new Set(['failed', 'error', 'err'])
const CANCELLED = new Set(['cancelled', 'canceled', 'aborted'])

export interface TransferTaskView extends TransferEvent {
  done: boolean
  failed: boolean
  cancelled: boolean
  /** SSE 差分速度（EMA 平滑），B/s */
  speed: number
  updatedAt: number
}

export interface SyncProgress {
  planId: string
  name: string
  total: number
  processed: number
  status: string
  error: string | null
}

interface PendingDownload {
  name: string
  createdAt: number
}

function deriveFlags(status: string) {
  const s = status.toLowerCase()
  return {
    done: DONE.has(s),
    failed: FAILED.has(s),
    cancelled: CANCELLED.has(s),
  }
}

export const useTransferStore = defineStore('transfer', {
  state: () => ({
    tasks: [] as TransferTaskView[],
    sseState: 'connecting' as SseState,
    expanded: false,
    /** 下载任务：创建后等待 SSE 完成再触发浏览器保存 */
    pendingDownloads: {} as Record<string, PendingDownload>,
    syncState: null as SyncProgress | null,
  }),
  getters: {
    activeCount(state): number {
      return state.tasks.filter((t) => !t.done && !t.failed && !t.cancelled).length
    },
    overall(state): { processed: number; total: number } {
      let processed = 0
      let total = 0
      for (const t of state.tasks) {
        if (t.done || t.failed || t.cancelled) continue
        processed += t.processed
        total += t.total
      }
      return { processed, total }
    },
    sortedTasks(state): TransferTaskView[] {
      return [...state.tasks].sort(
        (a, b) =>
          Number(a.done || a.failed || a.cancelled) - Number(b.done || b.failed || b.cancelled) ||
          b.updatedAt - a.updatedAt,
      )
    },
  },
  actions: {
    connect() {
      connectEvents({
        onState: (s) => {
          this.sseState = s
        },
        onEvent: (e) => this.applyEvent(e),
      })
      void this.fetchInitial()
    },
    async fetchInitial() {
      try {
        const list = await transfersApi.list()
        for (const raw of [...(list.active ?? []), ...(list.finished ?? [])]) {
          this.applyEvent(raw)
        }
      } catch {
        /* 后端不在线时静默 */
      }
    },

    applyEvent(e: TransferEvent) {
      // sync 执行进度单独路由到 syncState
      if (e.kind === 'sync' || (this.syncState && e.id === this.syncState.planId)) {
        this.syncState = {
          planId: e.id,
          name: e.name,
          total: e.total,
          processed: e.processed,
          status: e.status,
          error: e.error,
        }
        if (e.kind === 'sync') return
      }
      this.upsertTask(e)
    },

    upsertTask(e: TransferEvent) {
      const now = Date.now()
      const flags = deriveFlags(e.status)
      let t = this.tasks.find((x) => x.id === e.id)
      if (!t) {
        this.tasks.push({ ...e, ...flags, speed: 0, updatedAt: now })
        t = this.tasks[this.tasks.length - 1]
        if (this.tasks.length > 200) this.tasks.splice(0, this.tasks.length - 200)
      }
      const dt = (now - t.updatedAt) / 1000
      if (dt > 0.05 && e.processed >= t.processed && !flags.done && !flags.failed && !flags.cancelled) {
        const instant = (e.processed - t.processed) / dt
        t.speed = t.speed > 0 ? t.speed * 0.6 + instant * 0.4 : instant
      } else if (flags.done || flags.failed || flags.cancelled) {
        t.speed = 0
      }
      Object.assign(t, { ...e, ...flags, updatedAt: now })
      if (flags.done) this.tryFinishDownload(t.id)
    },

    // ---------- 下载（创建任务 → SSE 完成后触发浏览器保存） ----------
    async createDownload(remotePath: string, name: string) {
      const toast = useToastStore()
      try {
        const { task_id } = await downloadsApi.create(remotePath)
        this.pendingDownloads[task_id] = { name, createdAt: Date.now() }
        // 兜底：SSE 不可用或后端不推送下载进度时，20s 后直接触发流式下载
        window.setTimeout(() => this.triggerDownload(taskId => taskId === task_id, false), 20000)
        toast.info(`已创建下载任务：${name}`)
      } catch {
        /* toast 已由 client 处理 */
      }
    },
    /** 触发浏览器保存（a[download]） */
    triggerDownload(match: (taskId: string) => boolean, onlyFinished: boolean) {
      const toast = useToastStore()
      for (const taskId of Object.keys(this.pendingDownloads)) {
        if (!match(taskId)) continue
        const pending = this.pendingDownloads[taskId]
        const task = this.tasks.find((x) => x.id === taskId)
        if (onlyFinished) {
          if (task && !task.done) continue
          if (task?.failed) {
            delete this.pendingDownloads[taskId]
            toast.error(`下载失败：${pending.name}`)
            continue
          }
        }
        delete this.pendingDownloads[taskId]
        const a = document.createElement('a')
        a.href = downloadsApi.url(taskId)
        a.download = pending.name
        a.rel = 'noopener'
        document.body.appendChild(a)
        a.click()
        a.remove()
      }
    },
    tryFinishDownload(taskId: string) {
      if (this.pendingDownloads[taskId]) this.triggerDownload((id) => id === taskId, true)
    },

    // ---------- 任务操作 ----------
    async cancelTask(taskId: string) {
      const toast = useToastStore()
      try {
        await transfersApi.cancel(taskId)
        const t = this.tasks.find((x) => x.id === taskId)
        if (t && !t.done) {
          t.cancelled = true
          t.status = 'cancelled'
          t.speed = 0
        }
        toast.info('任务已取消')
      } catch {
        /* ignore */
      }
    },
    clearFinished() {
      this.tasks = this.tasks.filter((t) => !t.done && !t.failed && !t.cancelled)
    },

    // ---------- 本地上传（multipart XHR 进度，随后端 SSE 接管） ----------
    addLocalUpload(name: string, total: number): string {
      const id = `local-${uid()}`
      this.tasks.push({
        id,
        kind: 'upload',
        name,
        total,
        processed: 0,
        confirmed: false,
        status: 'running',
        error: null,
        done: false,
        failed: false,
        cancelled: false,
        speed: 0,
        updatedAt: Date.now(),
      })
      return id
    },
    updateLocalUpload(id: string, processed: number) {
      const t = this.tasks.find((x) => x.id === id)
      if (!t) return
      const now = Date.now()
      const dt = (now - t.updatedAt) / 1000
      if (dt > 0.1 && processed >= t.processed) {
        const instant = (processed - t.processed) / dt
        t.speed = t.speed > 0 ? t.speed * 0.6 + instant * 0.4 : instant
      }
      t.processed = processed
      t.updatedAt = now
    },
    finishLocalUpload(id: string, ok: boolean, error?: string) {
      const t = this.tasks.find((x) => x.id === id)
      if (!t) return
      t.speed = 0
      t.updatedAt = Date.now()
      if (ok) {
        t.processed = t.total
        t.done = true
        t.status = 'completed'
      } else {
        t.failed = true
        t.status = 'failed'
        t.error = error ?? '上传失败'
      }
    },

    // ---------- 同步执行 ----------
    startSync(planId: string) {
      this.syncState = { planId, name: '', total: 0, processed: 0, status: 'running', error: null }
    },
  },
})
