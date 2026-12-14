import { markRaw, type Component } from 'vue'

/** 一行色板中的单个色块（value = null 表示「无颜色」） */
export interface MenuSwatch {
  value: string | null
  color: string
  selected: boolean
  label: string
}

export interface MenuItem {
  label?: string
  icon?: Component
  danger?: boolean
  disabled?: boolean
  divider?: boolean
  /** 提供时渲染为一行圆形色块 */
  swatches?: MenuSwatch[]
  onSwatch?: (value: string | null) => void
  /** 提供时渲染为右侧弹出的子菜单（父项保持高亮并显示箭头） */
  children?: MenuItem[]
  /** 当前状态打勾（行尾、主题色） */
  checked?: boolean
  action?: () => void
}

export function menuItem(
  label: string,
  icon: Component | null,
  action: (() => void) | undefined,
  opts: { danger?: boolean; disabled?: boolean; checked?: boolean } = {},
): MenuItem {
  return {
    label,
    icon: icon ? markRaw(icon) : undefined,
    action,
    danger: opts.danger ?? false,
    disabled: opts.disabled ?? false,
    checked: opts.checked ?? false,
  }
}

export function menuDivider(): MenuItem {
  return { divider: true }
}

/** 带右侧子菜单的父项 */
export function menuSubmenu(label: string, icon: Component | null, children: MenuItem[]): MenuItem {
  return { label, icon: icon ? markRaw(icon) : undefined, children }
}

export function menuSwatches(
  label: string,
  swatches: MenuSwatch[],
  onSwatch: (value: string | null) => void,
): MenuItem {
  return { label, swatches, onSwatch }
}
