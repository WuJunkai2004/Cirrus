import { reactive } from 'vue'
import { useDialogsStore, type OperationProgressRequest, type OperationProgressState } from '../stores/dialogs'

/**
 * 开始后超过这个时长仍在进行才弹窗。批量 400ms；单项 2000ms——真机上单个删除请求 0.6~1.4 秒，
 * 「0 / 1 项」的进度条对单项没有信息量，弹半秒就关像闪烁；单项超过 2 秒说明确实慢，才给反馈
 */
const SHOW_DELAY_MS = 400
const SHOW_DELAY_SINGLE_MS = 2000
/** 批量请求的默认并发上限（与后端登记预检同口径） */
const DEFAULT_CONCURRENCY = 8

interface ProgressInit {
  action: string
  total: number
  indeterminate?: boolean
  cancellable?: boolean
  from?: string
  to?: string
}

interface ProgressHandle {
  state: OperationProgressState
  request: OperationProgressRequest
  /** 弹窗此刻是否开着（取消 = 立刻关窗，之后恒为 false） */
  shown(): boolean
  /** 停掉「到点弹窗」的定时器（收尾先调它） */
  stop(): void
  /** 关掉自己那层弹窗（没出现过则什么都不做） */
  closeIfShown(): void
  /** 失败停留态：把失败数与第一条原因写进弹窗，等用户点「关闭」；弹窗没出现过则立即返回 */
  stayFailed(count: number, message: string): Promise<void>
}

/** 建一份进度状态与弹窗请求：到点（SHOW_DELAY_MS）仍没收尾才入弹窗栈 */
function beginProgress(init: ProgressInit): ProgressHandle {
  const dialogs = useDialogsStore()
  const state = reactive<OperationProgressState>({
    action: init.action,
    total: init.total,
    indeterminate: init.indeterminate ?? false,
    from: init.from,
    to: init.to,
    cancellable: init.cancellable ?? true,
    done: 0,
    cancelled: false,
    failedCount: 0,
    failMessage: '',
  })
  let shown = false
  let settled = false
  let resolveDismiss: (() => void) | null = null
  const request: OperationProgressRequest = {
    kind: 'progress',
    state,
    cancel: () => {
      state.cancelled = true
      // 取消 = 立刻关窗（资源管理器同款）：在途请求照常结算，结果提示在收尾时出。
      // 不等在途结算——真实云端上每个在途请求要「重新列父目录 + 执行」好几秒，
      // 没有按钮、条也不动的弹窗僵在原地，看上去就像卡死
      closeIfShown()
    },
    dismiss: () => {
      const r = resolveDismiss
      resolveDismiss = null
      r?.()
    },
  }
  function stop() {
    settled = true
    clearTimeout(timer)
  }
  function closeIfShown() {
    if (!shown) return
    shown = false
    // 只关自己这一层：期间这层可能已被别处关掉（Esc 走 cancel / dismiss，不直接关）
    dialogs.close(request)
  }
  async function stayFailed(count: number, message: string) {
    if (!shown) return
    state.failedCount = count
    state.failMessage = message
    await new Promise<void>((r) => {
      resolveDismiss = r
    })
    closeIfShown()
  }
  const timer = setTimeout(
    () => {
      if (settled) return
      shown = true
      dialogs.open(request)
    },
    init.total <= 1 ? SHOW_DELAY_SINGLE_MS : SHOW_DELAY_MS
  )
  return { state, request, shown: () => shown, stop, closeIfShown, stayFailed }
}

/** 一个工作项：跑一件会结算的事；结算成功计入 done（按 weight 计），抛错记一次失败 */
export interface BatchItem {
  /** 本项结算成功时计入的完成数（缺省 1；一个请求带一批条目时 = 这批的条数） */
  weight?: number
  run: () => Promise<unknown>
}

/** 批量操作的结算结果 */
export interface BatchOutcome {
  /** 成功结算的项数（按 weight 累计） */
  done: number
  /** 失败的条目数（按 weight 计：一个请求带一批条目时 = 这批的条目数） */
  failed: number
  /** 第一条失败原因；无失败为 null */
  firstError: string | null
  /** 用户是否取消过本批（取消 = 不再发新请求，在途的等它们结算，已完成的保持完成） */
  cancelled: boolean
  /**
   * 结算完毕时弹窗是否还开着（有失败时失败汇总已停留在弹窗上，调用方不必再补一条失败 toast）。
   * 被取消过 = false：取消即关窗，结果（含在途请求的失败）由调用方并进一条提示
   */
  dialogShown: boolean
}

export interface RunBatchOptions {
  /** 操作名：标题「删除 3 项」与失败行「N 项删除失败」共用 */
  action: string
  /** 总项数（标题与计数分母）；缺省 = items 数 */
  total?: number
  /** 「从 … 到 …」小字（移动 / 复制用） */
  from?: string
  to?: string
  /** 进度条不确定态（整批一个请求、进度无法按项推进时）；缺省 false */
  indeterminate?: boolean
  /** 可否取消（缺省可）：false = 没有「取消」按钮，Esc / 关闭也关不掉 */
  cancellable?: boolean
  /** 并发上限（缺省 8；串行传 1） */
  concurrency?: number
  /** 工作项；单项失败的 toast 抑制交给 api 层的 silent 选项，这里只汇总计数 */
  items: BatchItem[]
}

/**
 * 跑一个批量操作并按需显示「操作进度」弹窗。约定：
 * - 开始一段时间后仍未完成才弹窗（批量 SHOW_DELAY_MS、单项 SHOW_DELAY_SINGLE_MS）；整批结束（含取消后的
 *   在途结算）弹窗自动关闭；
 * - 取消 = 立刻关窗，不再领取新项，在途的照常结算；
 * - 有失败项且弹窗还开着 → 弹窗停留显示「N 项{action}失败」与第一条原因，等用户点「关闭」；
 *   弹窗没开着（整批瞬失败、或被取消过）→ 立即返回，失败提示由调用方按 dialogShown=false
 *   自行补一条汇总；
 * - 单项失败不弹 toast（抑制在调用方的 api 请求上），这里只计数。
 */
export async function runBatchOperation(opts: RunBatchOptions): Promise<BatchOutcome> {
  const items = opts.items
  const progress = beginProgress({
    action: opts.action,
    total: opts.total ?? items.length,
    indeterminate: opts.indeterminate ?? false,
    cancellable: opts.cancellable ?? true,
    from: opts.from,
    to: opts.to,
  })
  let next = 0
  let failed = 0
  let firstError: string | null = null
  // 受控并发：每个 worker 领取下一个工作项；取消 = 不再领取新项，在途的等它们自然结算
  const worker = async () => {
    while (!progress.state.cancelled) {
      const i = next
      if (i >= items.length) return
      next += 1
      const item = items[i]
      try {
        await item.run()
        progress.state.done += item.weight ?? 1
      } catch (e) {
        // 失败按条目数计：一个请求带一批条目（如回收站 100 个 id 一批）失败就是这一批都失败
        failed += item.weight ?? 1
        if (firstError === null) firstError = e instanceof Error && e.message ? e.message : String(e)
      }
    }
  }
  const limit = Math.max(1, Math.min(opts.concurrency ?? DEFAULT_CONCURRENCY, items.length || 1))
  await Promise.all(Array.from({ length: limit }, worker))
  const dialogShown = progress.shown()
  progress.stop()
  if (failed > 0) await progress.stayFailed(failed, firstError ?? '')
  else progress.closeIfShown()
  return { done: progress.state.done, failed, firstError, cancelled: progress.state.cancelled, dialogShown }
}

/** 「整批一个请求」的操作的元信息（移动 / 复制） */
export interface TrackMeta {
  /** 操作名（标题「移动 3 项」） */
  action: string
  /** 项数（标题计数） */
  total: number
  /** 「从 … 到 …」小字 */
  from?: string
  to?: string
}

/**
 * 跑一个单请求的操作（移动 / 复制：云端异步执行，本进程拿不到进度）：
 * 超过 SHOW_DELAY_MS 未完成才弹「操作进度」弹窗——不确定态进度条、不可取消
 * （请求一旦发出，云端调用就停不下来，假装能取消会骗人）；请求返回（含失败）
 * 弹窗即关，结果与错误原样返回 / 抛出（409 冲突的「覆盖重试」交互留在调用方）。
 */
export async function runTrackedOperation<T>(meta: TrackMeta, work: () => Promise<T>): Promise<T> {
  const progress = beginProgress({
    action: meta.action,
    total: meta.total,
    indeterminate: true,
    cancellable: false,
    from: meta.from,
    to: meta.to,
  })
  try {
    return await work()
  } finally {
    progress.stop()
    progress.closeIfShown()
  }
}
