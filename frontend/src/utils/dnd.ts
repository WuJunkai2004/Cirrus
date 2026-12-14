import type { UploadEntry } from '../api/uploads'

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
