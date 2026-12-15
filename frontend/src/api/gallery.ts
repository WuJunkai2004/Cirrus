import { http, enc } from './client'
import type { GalleryResult } from './types'

export const galleryApi = {
  /** 跨目录汇总全部图片与视频；items 按修改时间倒序 */
  list: (path = '/') => http.get<GalleryResult>(`/api/gallery?path=${enc(path)}`),
}
