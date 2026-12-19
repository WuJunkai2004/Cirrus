/** 云端路径工具（一切操作基于云端路径，如 `/文档/报告.docx`） */

export function joinPath(dir: string, name: string): string {
  if (!dir || dir === '') return `/${name}`
  return dir.endsWith('/') ? dir + name : `${dir}/${name}`
}

export function parentPath(p: string): string {
  if (!p || p === '/') return '/'
  const trimmed = p.length > 1 && p.endsWith('/') ? p.slice(0, -1) : p
  const idx = trimmed.lastIndexOf('/')
  return idx <= 0 ? '/' : trimmed.slice(0, idx)
}

export function basename(p: string): string {
  const trimmed = p.length > 1 && p.endsWith('/') ? p.slice(0, -1) : p
  const idx = trimmed.lastIndexOf('/')
  return idx === -1 ? trimmed : trimmed.slice(idx + 1)
}

/**
 * path 是否落在 root 之内（含 root 本身）。按 `/` 切段比较：`/相册` 不算包含 `/相册2`，
 * 尾斜杠不影响；root 为 `/`（或空）时除点段外恒真。云端路径保持绝对形态，不改写成相对路径。
 * 任一段是 `.` / `..` 一律算出界（与后端 remote.rs::path_in_root 对齐）。
 */
export function isInRoot(root: string, path: string): boolean {
  const r = (root || '/').split('/').filter(Boolean)
  const p = (path || '/').split('/').filter(Boolean)
  if (r.some((s) => s === '.' || s === '..')) return false
  if (p.some((s) => s === '.' || s === '..')) return false
  if (!r.length) return true
  if (p.length < r.length) return false
  return r.every((seg, i) => p[i] === seg)
}

export function extname(name: string): string {
  const i = name.lastIndexOf('.')
  return i <= 0 ? '' : name.slice(i + 1).toLowerCase()
}

export const IMAGE_EXTS = new Set([
  'png',
  'jpg',
  'jpeg',
  'gif',
  'webp',
  'bmp',
  'svg',
  'avif',
  'heic',
  'heif',
  'ico',
  'tif',
  'tiff',
])
export const VIDEO_EXTS = new Set(['mp4', 'mkv', 'mov', 'avi', 'webm', 'flv', 'm4v', 'ts', 'wmv', 'mpg', 'mpeg'])
export const AUDIO_EXTS = new Set(['mp3', 'flac', 'm4a', 'aac', 'ogg', 'wav', 'wma', 'ape', 'opus'])
export const TEXT_EXTS = new Set([
  'txt',
  'md',
  'markdown',
  'json',
  'js',
  'ts',
  'css',
  'html',
  'xml',
  'yml',
  'yaml',
  'csv',
  'log',
  'ini',
  'conf',
  'toml',
  'sh',
  'bat',
  'ps1',
  'py',
  'rs',
  'go',
  'java',
  'c',
  'cpp',
  'h',
  'vue',
  'sql',
  'srt',
  'lrc',
  'gitignore',
  'lock',
])

export type FileKind = 'dir' | 'image' | 'video' | 'audio' | 'text' | 'file'

export function kindOf(name: string, kind: string): FileKind {
  if (kind === 'dir' || kind === 'folder') return 'dir'
  const e = extname(name)
  if (IMAGE_EXTS.has(e)) return 'image'
  if (VIDEO_EXTS.has(e)) return 'video'
  if (AUDIO_EXTS.has(e)) return 'audio'
  if (TEXT_EXTS.has(e)) return 'text'
  return 'file'
}

export function isImagePath(name: string): boolean {
  return IMAGE_EXTS.has(extname(name))
}
