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

/** 分组展示：组名小字在前，组内是切换胶囊（顺序与 PERMISSIONS 一致） */
const GROUPS: Array<{ label: string; perms: Permission[] }> = [
  { label: 'WebDAV', perms: ['dav-read', 'dav-write'] },
  { label: '网页', perms: ['web', 'web-upload', 'web-delete'] },
]

/** 每颗胶囊的文案：显示字与 title 都只写功能名（web-manage 是兼容别名，不再展示） */
const LABEL: Record<Permission, { text: string; title: string }> = {
  'dav-read': { text: '读', title: '读 WebDAV' },
  'dav-write': { text: '写', title: '写 WebDAV' },
  web: { text: '访问', title: '访问网页' },
  'web-upload': { text: '上传', title: '网页上传' },
  'web-delete': { text: '删除', title: '网页删除' },
  'web-manage': { text: '管理', title: '网页管理' },
}

/** 打开一项自动带上它隐含的前置项（写含读；删除 ⇒ 上传 ⇒ 访问网页，一次列全） */
const IMPLIED_BY: Partial<Record<Permission, Permission[]>> = {
  'dav-write': ['dav-read'],
  'web-upload': ['web'],
  'web-delete': ['web-upload', 'web'],
}

/** 关掉前置项时连带关掉的项（IMPLIED_BY 的反向；最终以后端回填为准） */
const DEPENDENTS: Partial<Record<Permission, Permission[]>> = {
  'dav-read': ['dav-write'],
  web: ['web-upload', 'web-delete'],
  'web-upload': ['web-delete'],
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
    <div v-for="g in GROUPS" :key="g.label" class="flex items-center gap-1">
      <span class="text-faint">{{ g.label }}</span>
      <button
        v-for="p in g.perms"
        :key="p"
        type="button"
        class="flex items-center gap-0.5 rounded-full px-2 py-0.5 text-xs transition-colors duration-150 disabled:cursor-default disabled:opacity-60"
        :class="
          modelValue.includes(p)
            ? 'bg-primary/15 text-primary'
            : 'bg-base-content/8 text-faint hover:bg-base-content/12'
        "
        :title="LABEL[p].title"
        :disabled="disabled"
        @click="toggle(p)"
      >
        <Check v-if="modelValue.includes(p)" :size="12" />
        {{ LABEL[p].text }}
      </button>
    </div>
  </div>
</template>
