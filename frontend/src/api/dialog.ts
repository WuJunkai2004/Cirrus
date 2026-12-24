import { http } from './client'
import type { PickRequest, PickResult } from './types'

export interface PickOptions {
  /** 对话框标题 */
  title?: string
  /** 初始目录（本机路径） */
  dir?: string
}

/**
 * 系统文件选择器（可多选）。后端弹原生对话框，请求会挂起到用户选择或取消；
 * 取消返回空数组。同一时刻只能有一个对话框，重复调用会得到 409（client 已弹 toast）。
 */
export async function pickLocalFiles(opts: PickOptions = {}): Promise<string[]> {
  const r = await http.post<PickResult, PickRequest>('/api/dialog/pick', {
    kind: 'files',
    multiple: true,
    ...opts,
  })
  return r.paths
}

/** 系统文件夹选择器；取消返回 null。 */
export async function pickLocalFolder(opts: PickOptions = {}): Promise<string | null> {
  const r = await http.post<PickResult, PickRequest>('/api/dialog/pick', { kind: 'folder', ...opts })
  return r.paths[0] ?? null
}
