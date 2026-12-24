import { defineStore } from 'pinia'
import { markRaw } from 'vue'
import type { AccountView, FileItem, GalleryItem } from '../api/types'

export interface PromptRequest {
  kind: 'prompt'
  title: string
  label: string
  value: string
  placeholder?: string
  confirmText?: string
  /** 提供时显示「覆盖/强制」勾选项（冲突重试） */
  withForce?: boolean
  forceLabel?: string
  submit: (value: string, force: boolean) => Promise<void> | void
}

export interface ConfirmRequest {
  kind: 'confirm'
  title: string
  /** 正文（可缺省：标题本身已说明后果时只留标题） */
  message?: string
  /** 补充说明（淡色小字，排在 message 下面） */
  detail?: string
  confirmText?: string
  danger?: boolean
  submit: () => Promise<void> | void
}

export interface PickerRequest {
  kind: 'picker'
  title: string
  initial?: string
  submit: (dir: string) => Promise<void> | void
}

export interface PreviewRequest {
  kind: 'preview'
  item: FileItem
  path: string
  /** 提供时为列表模式（图片时间线）：在这组条目内翻页 */
  list?: GalleryItem[]
  /** 列表模式下的当前下标 */
  index?: number
}

/** 「属性」对话框请求 */
export interface PropsRequest {
  kind: 'props'
  item: FileItem
  path: string
}

export interface UploadLocalRequest {
  kind: 'uploadLocal'
  /** 本机路径（文件或目录，递归；可多选） */
  localPaths: string[]
  remoteDir: string
}

/** 账号添加 / 编辑对话框请求 */
export interface AccountDialogRequest {
  kind: 'account'
  /** 提供时为编辑该账号；缺省 = 新建 */
  account?: AccountView
  /** 保存成功后回调（父级重拉账号列表） */
  saved: () => Promise<void> | void
}

/** 「操作进度」弹窗的实时状态：由 operationProgress composable 持有并更新，弹窗组件只读渲染 */
export interface OperationProgressState {
  /** 操作名（「删除」「移动」…）：标题「删除 3 项」与失败行「N 项删除失败」共用 */
  action: string
  /** 总项数（标题与计数分母） */
  total: number
  /** 进度条不确定态（整批一个请求、进度无法按项推进时，如移动 / 复制）；此时不显示计数 */
  indeterminate: boolean
  /** 「从 … 到 …」小字（移动 / 复制） */
  from?: string
  to?: string
  /** 可取消：显示「取消」按钮，Esc / 关闭 = 取消；不可取消时没有按钮、也关不掉 */
  cancellable: boolean
  /** 已完成项数（不确定态不显示） */
  done: number
  /** 用户已取消：「取消」按钮隐藏，在途请求结算后弹窗自动关闭 */
  cancelled: boolean
  /** > 0 = 失败停留态：弹窗留在原地，显示失败数与第一条原因，按钮变「关闭」 */
  failedCount: number
  /** 第一条失败原因 */
  failMessage: string
}

/** 「操作进度」弹窗请求：状态对象由发起方（operationProgress）持有，组件只回调意图 */
export interface OperationProgressRequest {
  kind: 'progress'
  state: OperationProgressState
  /** 用户取消（取消按钮 / Esc / 点背景） */
  cancel: () => void
  /** 失败停留态下用户点「关闭」 */
  dismiss: () => void
}

export type DialogRequest =
  | PromptRequest
  | ConfirmRequest
  | PickerRequest
  | PreviewRequest
  | UploadLocalRequest
  | PropsRequest
  | AccountDialogRequest
  | OperationProgressRequest

/** 栈条目：带自增 id 供叠放渲染时做 key（弹窗栈后开在上，Esc 只关栈顶） */
interface DialogEntry {
  id: number
  req: DialogRequest
}

let dialogSeq = 0

export const useDialogsStore = defineStore('dialogs', {
  state: () => ({ stack: [] as DialogEntry[] }),
  getters: {
    /** 栈顶的请求；没有弹窗时为 null（旧的单弹窗语义，仍被 watch / 安全重载判定使用） */
    current: (state): DialogRequest | null => state.stack[state.stack.length - 1]?.req ?? null,
  },
  actions: {
    /** 打开一层弹窗；已有弹窗时叠在上面 */
    open(req: DialogRequest) {
      dialogSeq += 1
      // markRaw：请求对象是静态载荷 + 回调，包一层响应式代理会让「按请求引用关自己那层」
      // 的身份比对（close / 监听确认框被取消）永远对不上
      this.stack.push({ id: dialogSeq, req: markRaw(req) })
    },
    /**
     * 关掉弹窗。不带参数 = 关掉栈顶那层（按钮 / Esc 都只从栈顶发起）；
     * 传入请求 = 只关掉持有该请求的那一层。**异步操作做完后的收尾必须用后一种**：
     * 操作在途时这层弹窗可能已经被 Esc 关掉、栈顶换了人，直接弹栈顶会误关别的弹窗。
     * 请求已不在栈里时什么都不做。
     */
    close(req?: DialogRequest) {
      if (!req) {
        this.stack.pop()
        return
      }
      const index = this.stack.findIndex((entry) => entry.req === req)
      if (index >= 0) this.stack.splice(index, 1)
    },
  },
})
