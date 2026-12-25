<script setup lang="ts">
import { Check } from 'lucide-vue-next'
import { PERMISSIONS, type Permission } from '../../api/types'

const props = defineProps<{
  /** 已授予的权限（v-model；每次更新发新数组，不原地改） */
  modelValue: Permission[]
  /** 请求在途时禁用整组胶囊 */
  disabled?: boolean
}>()

const emit = defineEmits<{
  'update:modelValue': [value: Permission[]]
}>()

/** 四级各一颗胶囊（顺序与 PERMISSIONS 一致）：读 → 写 → 覆盖改 → 删除。 */
const LABEL: Record<Permission, { text: string; title: string }> = {
  read: { text: '读', title: '读' },
  write: { text: '写', title: '写' },
  overwrite: { text: '覆盖改', title: '覆盖改' },
  delete: { text: '删除', title: '删除' },
}

/** 打开一项自动带上它隐含的前置项（删除 ⇒ 覆盖改 ⇒ 写 ⇒ 读，一次列全）。 */
const IMPLIED_BY: Partial<Record<Permission, Permission[]>> = {
  write: ['read'],
  overwrite: ['write', 'read'],
  delete: ['overwrite', 'write', 'read'],
}

/** 关掉前置项时连带关掉的项（IMPLIED_BY 的反向；最终以后端回填为准）。 */
const DEPENDENTS: Partial<Record<Permission, Permission[]>> = {
  read: ['write', 'overwrite', 'delete'],
  write: ['overwrite', 'delete'],
  overwrite: ['delete'],
}

function toggle(p: Permission) {
  if (props.disabled) return
  const next = new Set(props.modelValue)
  if (next.has(p)) {
    next.delete(p)
    for (const d of DEPENDENTS[p] ?? []) next.delete(d)
  } else {
    next.add(p)
    for (const i of IMPLIED_BY[p] ?? []) next.add(i)
  }
  // 按 PERMISSIONS 的固定顺序输出新数组
  emit(
    'update:modelValue',
    PERMISSIONS.filter((x) => next.has(x))
  )
}
</script>

<template>
  <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
    <button
      v-for="p in PERMISSIONS"
      :key="p"
      type="button"
      :data-perm="p"
      class="flex items-center gap-0.5 rounded-full px-2 py-0.5 text-xs transition-colors duration-150 disabled:cursor-default disabled:opacity-60"
      :class="
        modelValue.includes(p) ? 'bg-primary/15 text-primary' : 'bg-base-content/8 text-faint hover:bg-base-content/12'
      "
      :title="LABEL[p].title"
      :disabled="disabled"
      @click="toggle(p)"
    >
      <Check v-if="modelValue.includes(p)" :size="12" />
      {{ LABEL[p].text }}
    </button>
  </div>
</template>
