import { defineStore } from 'pinia'
import { downloadsApi } from '../api/downloads'
import { connectEvents, type SseState } from '../api/sse'
import { transfersApi } from '../api/transfers'
import type { TransferEvent } from '../api/types'
import { percent, uid } from '../utils/format'
import { useTabsStore } from './tabs'
import { useToastStore } from './toast'

const DONE = new Set(['completed', 'done', 'finished', 'success', 'ok'])
const FAILED = new Set(['failed', 'error', 'err'])
const CANCELLED = new Set(['cancelled', 'canceled', 'aborted'])

// ---------- 上传收尾的合并窗口（模块级：与 store 实例一一对应，无需响应式） ----------
/** 待认领的上传槽位：本窗口发起的上传在拿到后端 task_id 前先登记 */
interface UploadSlot {
  /** 发起时创建的本地任务行 id（本机路径上传没有本地行，为 null） */
  rowId: string | null
  at: number
}
const uploadSlots: UploadSlot[] = []
/** 已认领的后端上传任务 id：终态时据此弹「上传完成 / 失败」提示 */
const ownedUploads = new Set<string>()
/** 终态上传的提示缓冲：与全局刷新共用一个合并窗口 */
const outcomeBuf: { ok: boolean; name: string; error: string | null }[] = []
let outcomeTimer: number | null = null
/** 多个任务几乎同时完成时合并成一次提示 + 一次刷新 */
const OUTCOME_DELAY = 500
/** 槽位泄漏兜底：超过时限还没认领的槽位不再认领（避免误认别人的任务） */
const SLOT_TTL = 60_000

function pruneSlots() {
  const cutoff = Date.now() - SLOT_TTL
  while (uploadSlots.length && uploadSlots[0].at < cutoff) uploadSlots.shift()
}

/** 合并窗口到点：提示一次（成功 / 失败分开合并），并让所有文件视图刷新一次 */
function flushUploadOutcomes() {
  outcomeTimer = null
  const fails = outcomeBuf.filter((o) => !o.ok)
  const oks = outcomeBuf.filter((o) => o.ok)
  outcomeBuf.length = 0
  const toast = useToastStore()
  if (fails.length === 1) toast.error(`上传失败：${fails[0].name}（${fails[0].error ?? '原因不明'}）`)
  else if (fails.length > 1) toast.error(`${fails.length} 项上传失败（${fails[0].error ?? '原因不明'}）`)
  if (oks.length === 1) toast.success(`上传完成：${oks[0].name}`)
  else if (oks.length > 1) toast.success(`上传完成：${oks.length} 项`)
  useTabsStore().bumpRefresh()
}

export interface TransferTaskView extends TransferEvent {
  done: boolean
  failed: boolean
  cancelled: boolean
  /** SSE 差分速度（EMA 平滑），B/s */
  speed: number
  updatedAt: number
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

/** 单任务的进度显示模型：终态且没有字节信息（total <= 0）时不画条，绝不能显示成 0% */
export interface TransferProgressView {
  /** 是否显示进度条 / 百分比 / 字节数 */
  show: boolean
  /** 条宽与百分比文字（0~100） */
  percent: number
  processed: number
  total: number
}

export function transferProgress(t: TransferTaskView): TransferProgressView {
  const ended = t.done || t.failed || t.cancelled
  if (ended && t.total <= 0) return { show: false, percent: 0, processed: 0, total: 0 }
  // 已成功结束：一律按 100% 显示（成功收尾时 processed 可能略小于 total）
  if (t.done) return { show: true, percent: 100, processed: t.total, total: t.total }
  return { show: true, percent: percent(t.processed, t.total), processed: t.processed, total: t.total }
}

export const useTransferStore = defineStore('transfer', {
  state: () => ({
    tasks: [] as TransferTaskView[],
    sseState: 'connecting' as SseState,
    expanded: false,
    /** 下载任务：创建后等待 SSE 完成再触发浏览器保存 */
    pendingDownloads: {} as Record<string, PendingDownload>,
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
          b.updatedAt - a.updatedAt
      )
    },
  },
  actions: {
    connect() {
      let prevState: SseState | null = null
      connectEvents({
        onState: (s) => {
          const wasError = prevState === 'error'
          this.sseState = s
          prevState = s
          // 断线重连后重放任务列表，补上错过的事件（重放不算实时，不触发提示与刷新）
          if (wasError && s === 'open') void this.fetchInitial()
        },
        onEvent: (e) => this.applyEvent(e, true),
      })
      void this.fetchInitial()
    },
    async fetchInitial() {
      try {
        const list = await transfersApi.list()
        for (const raw of list) {
          this.applyEvent(raw)
        }
      } catch {
        /* 后端不在线时静默 */
      }
    },

    applyEvent(e: TransferEvent, live = false) {
      // 同步（kind = sync）与其他任务一样进 tasks，传输页 / dock 都能看到
      this.upsertTask(e, live)
    },

    upsertTask(e: TransferEvent, live = false) {
      const now = Date.now()
      const flags = deriveFlags(e.status)
      let t = this.tasks.find((x) => x.id === e.id)
      const isNew = !t
      const wasActive = !!t && !t.done && !t.failed && !t.cancelled
      if (!t) {
        this.tasks.push({ ...e, ...flags, speed: 0, updatedAt: now })
        t = this.tasks[this.tasks.length - 1]
        if (this.tasks.length > 200) this.tasks.splice(0, this.tasks.length - 200)
        // 实时事件带来全新上传任务且本窗口有待认领的上传：认领并把本地行并进来
        //（后端 register_transfer 的广播可能比上传响应先到，两种到达顺序都只留一行）
        if (live && e.kind === 'upload') this.claimNewUploadTask(e.id)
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
      // 上传任务在实时事件中进入终态（含一上来就是终态，覆盖 SSE 断线错过中间事件）：
      // 提示与全局刷新进合并窗口；历史重放（live = false）绝不触发
      const ended = flags.done || flags.failed || flags.cancelled
      if (live && e.kind === 'upload' && ended && (isNew || wasActive)) {
        // 取消是用户主动操作（取消时已有提示），不重复弹
        if (!flags.cancelled && ownedUploads.has(e.id)) {
          outcomeBuf.push({ ok: flags.done, name: e.name, error: e.error })
        }
        if (outcomeTimer === null) outcomeTimer = window.setTimeout(flushUploadOutcomes, OUTCOME_DELAY)
      }
    },

    // ---------- 下载（创建任务 → SSE 完成后触发浏览器保存） ----------
    async createDownload(remotePath: string, name: string) {
      const toast = useToastStore()
      try {
        const { task_id } = await downloadsApi.create(remotePath)
        this.pendingDownloads[task_id] = { name, createdAt: Date.now() }
        // 兜底：SSE 不可用或后端不推送下载进度时，20s 后直接触发流式下载
        window.setTimeout(() => this.triggerDownload((taskId) => taskId === task_id, false), 20000)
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
    /** 发起本地上传：建一条本地任务行（只跟踪浏览器 → 本地服务的进度），并登记待认领槽位 */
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
      pruneSlots()
      uploadSlots.push({ rowId: id, at: Date.now() })
      return id
    },
    /** 本机路径上传没有本地任务行，只登记槽位（响应带回 task_id 后由后端行接管） */
    expectLocalUpload() {
      pruneSlots()
      uploadSlots.push({ rowId: null, at: Date.now() })
    },
    /** 上传没能交给后端任务（请求失败 / 旧后端无 task_id）时作废槽位 */
    releaseUploadSlot(rowId: string | null = null) {
      const i = uploadSlots.findIndex((s) => (s.rowId ?? null) === (rowId ?? null))
      if (i !== -1) uploadSlots.splice(i, 1)
    },
    /**
     * 上传响应带回 task_id：认领后端任务，本地行就地并入（见 mergeLocalUploadInto）。
     * 返回 false 表示响应没有 task_id（旧后端 / mock 未对齐），调用方应保持原有行为。
     */
    claimUploadTask(taskId: string | null): boolean {
      if (!taskId) return false
      pruneSlots()
      if (!ownedUploads.has(taskId)) this.adoptPendingSlot(taskId)
      return true
    },
    /**
     * 上传响应带回 task_id 且事件通道在线：认领后端任务并确保本地行并入（槽位被
     * 误耗时也按响应给的 task_id 兜底合并）。返回 false 表示走不了交接
     * （无 task_id 或事件通道离线），调用方保持原有立即收尾。
     */
    adoptUpload(rowId: string, taskId: string | null): boolean {
      if (!taskId || this.sseState !== 'open') return false
      this.claimUploadTask(taskId)
      this.mergeLocalUploadInto(rowId, taskId)
      return true
    },
    /** 实时事件带来的全新上传任务：有待认领槽位时认作本窗口发起的任务 */
    claimNewUploadTask(taskId: string) {
      pruneSlots()
      // 没有待认领槽位就是别处（其他窗口 / 页面加载前）发起的任务：不认领、不提示
      if (ownedUploads.has(taskId) || !uploadSlots.length) return
      this.adoptPendingSlot(taskId)
    },
    /** 消耗一个待认领槽位，并把槽位对应的本地行并入后端任务 */
    adoptPendingSlot(taskId: string) {
      const slot = uploadSlots.shift()
      ownedUploads.add(taskId)
      if (slot?.rowId) this.mergeLocalUploadInto(slot.rowId, taskId)
    },
    /** 本地行并入后端任务：后端行已到则删本地行，还没到则本地行直接顶后端 id */
    mergeLocalUploadInto(rowId: string, taskId: string) {
      const local = this.tasks.find((x) => x.id === rowId)
      if (!local || local.id === taskId) return
      const remote = this.tasks.find((x) => x.id === taskId)
      if (remote) this.tasks.splice(this.tasks.indexOf(local), 1)
      else local.id = taskId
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
  },
})
