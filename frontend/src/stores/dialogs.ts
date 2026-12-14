import { defineStore } from 'pinia'
import type { FileItem } from '../api/types'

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
  /** move/copy 显示来源提示；pick 纯选择 */
  mode: 'move' | 'copy' | 'pick'
  sources?: string[]
  initial?: string
  submit: (dir: string) => Promise<void> | void
}

export interface PreviewRequest {
  kind: 'preview'
  item: FileItem
  path: string
}

export interface UploadLocalRequest {
  kind: 'uploadLocal'
  localPath: string
  remoteDir: string
}

export type DialogRequest = PromptRequest | ConfirmRequest | PickerRequest | PreviewRequest | UploadLocalRequest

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
