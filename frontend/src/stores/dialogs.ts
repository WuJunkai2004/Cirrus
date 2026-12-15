import { defineStore } from 'pinia'
import type { FileItem, GalleryItem } from '../api/types'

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
  message: string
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

export type DialogRequest =
  | PromptRequest
  | ConfirmRequest
  | PickerRequest
  | PreviewRequest
  | UploadLocalRequest
  | PropsRequest

export const useDialogsStore = defineStore('dialogs', {
  state: () => ({ current: null as DialogRequest | null }),
  actions: {
    open(req: DialogRequest) {
      this.current = req
    },
    close() {
      this.current = null
    },
  },
})
