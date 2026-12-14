import { markRaw, type Component } from 'vue'

export interface MenuItem {
  label?: string
  icon?: Component
  danger?: boolean
  disabled?: boolean
  divider?: boolean
  action?: () => void
}

export function menuItem(
  label: string,
  icon: Component | null,
  action: (() => void) | undefined,
  opts: { danger?: boolean; disabled?: boolean } = {},
): MenuItem {
  return {
    label,
    icon: icon ? markRaw(icon) : undefined,
    action,
    danger: opts.danger ?? false,
    disabled: opts.disabled ?? false,
  }
}

export function menuDivider(): MenuItem {
  return { divider: true }
}
