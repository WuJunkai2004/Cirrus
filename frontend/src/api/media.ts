import { enc } from './client'

/** 缩略图（懒加载使用） */
export function thumbUrl(path: string): string {
  return `/api/thumb?path=${enc(path)}`
}

/** 图片/媒体预览（后端带 Range 服务，视频可拖动） */
export function previewUrl(path: string): string {
  return `/api/preview?path=${enc(path)}`
}
