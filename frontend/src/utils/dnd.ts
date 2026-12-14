import type { UploadEntry } from '../api/uploads'
import { joinPath } from './path'

/** 递归收集拖拽条目（webkitGetAsEntry，支持文件夹） */
function entryFile(entry: FileSystemFileEntry): Promise<File> {
  return new Promise((resolve, reject) => entry.file(resolve, reject))
}

function dirEntries(dir: FileSystemDirectoryEntry): Promise<FileSystemEntry[]> {
  const reader = dir.createReader()
  const out: FileSystemEntry[] = []
  return new Promise((resolve, reject) => {
    const step = () => {
      reader.readEntries((batch) => {
        if (!batch.length) resolve(out)
        else {
          out.push(...batch)
          step()
        }
      }, reject)
    }
    step()
  })
}

async function walk(entry: FileSystemEntry, prefix: string, out: UploadEntry[]): Promise<void> {
  if (entry.isFile) {
    try {
      const file = await entryFile(entry as FileSystemFileEntry)
      out.push({ file, relPath: prefix + entry.name })
    } catch {
      /* 跳过无法读取的条目 */
    }
  } else if (entry.isDirectory) {
    const children = await dirEntries(entry as FileSystemDirectoryEntry)
    for (const c of children) await walk(c, `${prefix}${entry.name}/`, out)
  }
}

/**
 * 注意：webkitGetAsEntry 必须在 drop 事件同步阶段调用（await 之前），
 * 否则 DataTransferItemList 会被清空。
 */
export async function collectDroppedFiles(dt: DataTransfer): Promise<UploadEntry[]> {
  const out: UploadEntry[] = []
  const entries: (FileSystemEntry | null)[] = dt.items
    ? Array.from(dt.items).map((item) => {
        try {
          return item.webkitGetAsEntry?.() ?? null
        } catch {
          return null
        }
      })
    : []
  for (const e of entries) {
    if (e) await walk(e, '', out)
  }
  if (!out.length) {
    for (const f of Array.from(dt.files ?? [])) out.push({ file: f, relPath: f.name })
  }
  return out
}

export function dragHasFiles(e: DragEvent): boolean {
  return Array.from(e.dataTransfer?.types ?? []).includes('Files')
}

/** 判断剪贴板纯文本是否像本地路径（Ctrl+V 本地路径上传） */
export function looksLikeLocalPath(text: string): boolean {
  const t = text.trim()
  if (!t || t.includes('\n')) return false
  return /^[a-zA-Z]:[\\/]/.test(t) || t.startsWith('\\\\') || t.startsWith('/')
}

// ============ 内部文件拖拽（移动/复制） ============
// dataTransfer.getData() 在 dragover 阶段不可读（浏览器安全限制），
// 跨窗格判断统一走此模块级单例，drop 后由消费方清空。

export const DND_MIME = 'application/x-cirrus-files'

export interface DragPayload {
  /** 拖动来源目录 */
  dir: string
  /** 拖动的条目名（均为 dir 下的名字） */
  names: string[]
}

let dragCurrent: DragPayload | null = null

export function setDragPayload(p: DragPayload | null): void {
  dragCurrent = p
}

export function dragPayload(): DragPayload | null {
  return dragCurrent
}

function normDir(p: string): string {
  const t = p.replace(/\/+$/, '')
  return t === '' ? '/' : t
}

/** 目标与来源目录是否相同（无操作） */
export function sameDir(a: string, b: string): boolean {
  return normDir(a) === normDir(b)
}

/** 把条目放入 targetDir 是否非法（拖到其自身或其子目录内） */
export function invalidInto(targetDir: string, src: DragPayload): boolean {
  const t = normDir(targetDir)
  for (const n of src.names) {
    const s = normDir(joinPath(src.dir, n))
    if (t === s || t.startsWith(`${s}/`)) return true
  }
  return false
}
