import { enc } from './client'

/** 缩略图代理 URL：v 为版本串（大小+修改时间），文件变更时 URL 自动轮换以击穿浏览器缓存 */
export function thumbUrl(path: string, version?: string): string {
  const v = version ? `&v=${enc(version)}` : ''
  return `/api/thumb?path=${enc(path)}${v}`
}

/** 图片/媒体预览（后端带 Range 服务，视频可拖动） */
export function previewUrl(path: string): string {
  return `/api/preview?path=${enc(path)}`
}
