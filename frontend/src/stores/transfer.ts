import { defineStore } from 'pinia'
import { downloadsApi } from '../api/downloads'
import { http } from '../api/client'
import { connectEvents, type SseState } from '../api/sse'
import { transfersApi } from '../api/transfers'
import type { DownloadLink, TransferView, TransferStatus } from '../api/types'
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
/** 上传数据流断了之后，给后端多久自行把任务收尾（它要把已落盘的文件传完） */
const BROKEN_GRACE = 30_000
/** 正在算哈希的上传行 → 停止计算的函数（用户取消这一行时调用；后端还不认识这个 id） */
const hashingCancels = new Map<string, () => void>()

function pruneSlots() {
  const cutoff = Date.now() - SLOT_TTL
  while (uploadSlots.length && uploadSlots[0].at < cutoff) uploadSlots.shift()
}

// ---------- 浏览器下载的触发 ----------
// 下载请求不经顶层窗口导航：跨源的对象存储直链若回的不是附件、或接口报错回的是 JSON，
// 也只会落进一个隐藏的 iframe，不会把整个应用（PWA 独立窗口）换掉。
let downloadFrame: HTMLIFrameElement | null = null
/** 触发一次到 url 的下载（文件名由响应的 Content-Disposition 决定） */
function navigateDownload(url: string) {
  if (!downloadFrame) {
    downloadFrame = document.createElement('iframe')
    downloadFrame.name = 'cirrus-download'
    downloadFrame.hidden = true
    document.body.appendChild(downloadFrame)
  }
  const a = document.createElement('a')
  a.href = url
  // 同源地址（/api/downloads/{id}）必须带 download：Chrome 才把它当下载请求直接发出。
  // 没有它就是一次路由导航，会被 Service Worker 的导航回退接管、回成 index.html，
  // 下载永远不会开始（出过）。跨源直链上这个属性被浏览器忽略，文件名仍由响应头决定。
  a.download = ''
  a.target = 'cirrus-download'
  document.body.appendChild(a)
  a.click()
  a.remove()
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

export interface TransferTaskView extends TransferView {
  done: boolean
  failed: boolean
  cancelled: boolean
  /** SSE 差分速度（EMA 平滑），B/s */
  speed: number
  updatedAt: number
  /**
   * 本地行还在算哈希（两步上传并入后端任务之前）：进度条画不确定态——条在动，
   * 但不显示百分比与字节、到不了 100%；并入后端任务后由真实进度接管。
   * 不进 TransferView（后端不认识这个字段），事件合并不覆盖它，并入时显式清掉。
   */
  indeterminate?: boolean
}

/** 目录下载任务的显示名：任务在实时事件里失败时弹提示，其它终态只删记录 */
interface PendingDownload {
  name: string
}

function deriveFlags(status: TransferStatus) {
  const s = status.toLowerCase()
  return {
    done: DONE.has(s),
    failed: FAILED.has(s),
    cancelled: CANCELLED.has(s),
  }
}

/** 单任务的进度显示模型：终态且没有字节信息（total <= 0）时不画条，绝不能显示成 0% */
export interface TransferProgressView {
  /** 是否显示进度条（不确定态也显示条，但不带百分比与字节） */
  show: boolean
  /** 不确定态：有事在做但没有可显示的量（算哈希期间；后端任务总量出来之前），条在动、无百分比无字节 */
  indeterminate: boolean
  /** 条宽与百分比文字（0~100） */
  percent: number
  processed: number
  total: number
}

const HIDDEN_BAR: TransferProgressView = { show: false, indeterminate: false, percent: 0, processed: 0, total: 0 }

export function transferProgress(t: TransferTaskView): TransferProgressView {
  const ended = t.done || t.failed || t.cancelled
  // 进行中但没有可显示的量：算哈希的本地行；后端任务在总量出来之前（保存目录要先列
  // 整棵树、下载到本机 / 同步「立即运行」要先做计划）total 还是 0——条在动，无百分比
  // 无字节，也到不了 100%；总量一到走下面的确定态分支
  if (!ended && (t.indeterminate || t.total <= 0))
    return { show: true, indeterminate: true, percent: 0, processed: 0, total: 0 }
  // 终态且没有字节信息（含哈希期间就被取消的行）：不画条，绝不能显示成 0%
  if (ended && (t.total <= 0 || t.indeterminate)) return HIDDEN_BAR
  // 已成功结束：一律按 100% 显示（成功收尾时 processed 可能略小于 total）
  if (t.done) return { show: true, indeterminate: false, percent: 100, processed: t.total, total: t.total }
  return {
    show: true,
    indeterminate: false,
    percent: percent(t.processed, t.total),
    processed: t.processed,
    total: t.total,
  }
}

export const useTransferStore = defineStore('transfer', {
  state: () => ({
    tasks: [] as TransferTaskView[],
    sseState: 'connecting' as SseState,
    expanded: false,
    /** 目录下载任务的显示名（失败提示用；任务行本身仍照常进列表） */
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
        // 没有确定量的行（算哈希；后端任务总量出来之前）不进合计：合计只累计确定量，
        // 全是没有确定量的行时 total 为 0，胶囊据此画滑动小节（TransferDock）
        if (t.indeterminate || t.total <= 0) continue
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

    applyEvent(e: TransferView, live = false) {
      // 同步（kind = sync）与其他任务一样进 tasks，传输页 / dock 都能看到
      this.upsertTask(e, live)
    },

    upsertTask(e: TransferView, live = false) {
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
      // 目录下载任务收尾：实时事件里失败弹提示；进入终态就删记录（历史重放 live = false 不提示）
      if (e.kind === 'download' && this.pendingDownloads[e.id]) {
        if (live && flags.failed) {
          const pending = this.pendingDownloads[e.id]
          useToastStore().error(`下载失败：${pending.name}（${e.error ?? '原因不明'}）`)
        }
        if (flags.done || flags.failed || flags.cancelled) delete this.pendingDownloads[e.id]
      }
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

    // ---------- 下载（文件走预签名直链；目录建任务后立即让浏览器取流，进度走 SSE） ----------
    async createDownload(remotePath: string, name: string, isDir: boolean) {
      try {
        if (!isDir) {
          // 单文件：拿对象存储的预签名直链，让浏览器直连（后端不中转、不产生任务行）
          const link = await http.get<DownloadLink>(downloadsApi.fileUrl(remotePath))
          navigateDownload(link.url)
          return
        }
        // 目录：建任务后立即触发取流（后端一连上 GET url 就开始打包下发，不等 finished）
        const { task_id } = await downloadsApi.create(remotePath)
        this.pendingDownloads[task_id] = { name }
        navigateDownload(downloadsApi.url(task_id))
      } catch {
        /* toast 已由 client 处理 */
      }
    },

    // ---------- 任务操作 ----------
    async cancelTask(taskId: string) {
      const toast = useToastStore()
      // 还在算哈希的本地行：直接停计算、不发登记（后端不认识 local- id，调接口没有意义）
      const hashing = hashingCancels.get(taskId)
      if (hashing) {
        hashingCancels.delete(taskId)
        hashing()
        const t = this.tasks.find((x) => x.id === taskId)
        if (t && !t.done) {
          t.cancelled = true
          t.status = 'cancelled'
          t.speed = 0
        }
        toast.info('任务已取消')
        return
      }
      try {
        await transfersApi.cancel({ id: taskId })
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

    // ---------- 本地上传（本地任务行 + 待认领槽位，随后端 SSE 接管） ----------
    /**
     * 发起本地上传：建一条本地任务行并登记待认领槽位。老流程里它跟踪浏览器 → 本地服务的
     * XHR 进度；两步流程里它在拖入当下就给反馈（算哈希期间是不确定态：indeterminate），
     * 登记响应一到就并入后端任务。
     */
    addLocalUpload(name: string, total: number, opts: { indeterminate?: boolean } = {}): string {
      const id = `local-${uid()}`
      this.tasks.push({
        id,
        kind: 'upload',
        name,
        total,
        processed: 0,
        // 后端快照的必填字段在本地行里还没有真实值：位置并入后端任务后由它接管，
        // 确认字节与创建时刻给初值（显示逻辑不看这几个字段）
        confirmed: 0,
        target: '',
        createdAt: Date.now(),
        note: null,
        status: 'running',
        error: null,
        done: false,
        failed: false,
        cancelled: false,
        speed: 0,
        updatedAt: Date.now(),
        indeterminate: opts.indeterminate === true,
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
      // 并入即出不确定态：从这一刻起这条行走后端事件的真实进度
      local.indeterminate = false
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
        // 旧代码写的是 'completed'（后端从不发这个值）；契约枚举里成功是 'finished'
        t.status = 'finished'
      } else {
        t.failed = true
        t.status = 'failed'
        t.error = error ?? '上传失败'
      }
    },

    // ---------- 浏览器上传的两步流程（先登记、再流式发数据）的收尾 ----------
    /** 算哈希期间登记停止计算的入口；哈希结束（无论成败）要注销 */
    registerHashingCancel(rowId: string, cancel: () => void) {
      hashingCancels.set(rowId, cancel)
    },
    disposeHashingCancel(rowId: string) {
      hashingCancels.delete(rowId)
    },
    /**
     * 登记没成（冲突 / 出错 / 全部已在云端）：撤掉拖入当下建的那条本地行，
     * 不留一条没有后端任务的行。
     */
    dropLocalUpload(rowId: string) {
      hashingCancels.delete(rowId)
      this.releaseUploadSlot(rowId)
      this.tasks = this.tasks.filter((t) => t.id !== rowId)
    },
    /**
     * 上传数据流意外断了（网络错误、页面被关）：后端一般已感知断开、让任务失败收尾；
     * 连接半开（睡眠 / 拔网线）时它感知不到，等一会儿还没到终态就取消掉，
     * 不留永远进行中的任务（它会挡住前端自更新）。
     */
    async settleBrokenUpload(taskId: string) {
      await new Promise((r) => setTimeout(r, BROKEN_GRACE))
      const t = this.tasks.find((x) => x.id === taskId)
      if (t && !t.done && !t.failed && !t.cancelled) await this.cancelTask(taskId)
    },
  },
})
