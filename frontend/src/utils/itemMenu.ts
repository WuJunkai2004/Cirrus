import { Pin, PinOff } from 'lucide-vue-next'
import type { FileItem } from '../api/types'
import { LABEL_COLORS, useLabelsStore } from '../stores/labels'
import { usePinsStore } from '../stores/pins'
import { menuItem, menuSwatches, type MenuSwatch } from './menu'
import { joinPath } from './path'

/** 「固定到侧边栏 / 从侧边栏取消固定」；非文件夹返回 null */
export function pinMenuItem(item: FileItem, dir: string) {
  if (item.kind !== 'dir') return null
  const pins = usePinsStore()
  const path = joinPath(dir, item.name)
  const pinned = pins.has(path)
  return menuItem(
    pinned ? '从侧边栏取消固定' : '固定到侧边栏',
    pinned ? PinOff : Pin,
    () => pins.toggle(path),
  )
}

/** 「颜色」色板行（一行圆形色块，首项为「无颜色」）；非文件夹返回 null */
export function colorMenuItem(item: FileItem, dir: string) {
  if (item.kind !== 'dir') return null
  const labels = useLabelsStore()
  const path = joinPath(dir, item.name)
  const current = labels.get(path)
  const swatches: MenuSwatch[] = [
    { value: null, color: '', selected: current === null, label: '无颜色' },
    ...LABEL_COLORS.map((c) => ({
      value: c.key,
      color: c.hex,
      selected: current === c.key,
      label: c.name,
    })),
  ]
  return menuSwatches('颜色', swatches, (value) => labels.set(path, value))
}
