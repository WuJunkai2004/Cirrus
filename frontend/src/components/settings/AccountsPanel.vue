<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { KeyRound, Pencil, Plus, Trash2 } from 'lucide-vue-next'
import { accountsApi } from '../../api/accounts'
import type { AccountView, Permission } from '../../api/types'
import { useDialogsStore } from '../../stores/dialogs'
import SettingsPanel from './SettingsPanel.vue'
import PermissionCapsules from './PermissionCapsules.vue'

const dialogs = useDialogsStore()

const accounts = ref<AccountView[]>([])
const loading = ref(true)
const failed = ref(false)
/** 权限请求在途的账号 id：只禁用这一行的胶囊 */
const pendingId = ref<string | null>(null)

async function load() {
  try {
    accounts.value = (await accountsApi.list()).accounts
    failed.value = false
  } catch {
    accounts.value = []
    failed.value = true
  } finally {
    loading.value = false
  }
}

onMounted(load)

/** 用接口返回的账号覆盖列表里同一行（权限即存与保存对话框的回填都走这里） */
function replaceAccount(updated: AccountView) {
  const index = accounts.value.findIndex((a) => a.id === updated.id)
  if (index >= 0) accounts.value[index] = updated
}

/** 打开添加 / 编辑账号对话框；保存成功后重拉列表 */
function openAccountDialog(account?: AccountView) {
  dialogs.open({
    kind: 'account',
    account,
    saved: () => load(),
  })
}

/**
 * 点胶囊即存（没有保存按钮）：先按点出来的值乐观更新这一行，请求期间整行胶囊禁用；
 * 用返回值回填这一行，失败时（client 已弹 toast）恢复原状。
 */
async function togglePermissions(a: AccountView, permissions: Permission[]) {
  if (pendingId.value) return
  const before = a.permissions
  a.permissions = permissions
  pendingId.value = a.id
  try {
    replaceAccount(await accountsApi.update({ id: a.id, permissions }))
  } catch {
    a.permissions = before
  } finally {
    pendingId.value = null
  }
}

function deleteAccount(a: AccountView) {
  dialogs.open({
    kind: 'confirm',
    title: '删除账号',
    message: `删除账号「${a.name}」？`,
    confirmText: '删除',
    danger: true,
    submit: async () => {
      await accountsApi.remove({ id: a.id })
      await load()
    },
  })
}
</script>

<template>
  <SettingsPanel group="dav-users" title="账号" :icon="KeyRound">
    <template #actions>
      <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="openAccountDialog()">
        <Plus :size="14" />
        添加账号
      </button>
    </template>

    <div v-if="loading" data-settings-row class="py-2 text-xs text-faint">读取设置…</div>
    <div v-else-if="failed" data-settings-row class="py-2 text-xs text-faint">后端不可达</div>
    <template v-else>
      <div v-if="!accounts.length" data-settings-row class="py-2 text-xs text-faint">没有账号</div>
      <div v-for="a in accounts" :key="a.id" data-settings-row class="py-2 text-xs">
        <div class="flex min-h-5 items-center gap-3">
          <span class="min-w-0 shrink truncate font-mono">{{ a.name }}</span>
          <span class="min-w-0 flex-1 truncate text-faint" :title="a.root">{{ a.root }}</span>
          <div class="flex shrink-0 items-center gap-1">
            <button class="icon-btn h-6 w-6" title="编辑" @click="openAccountDialog(a)">
              <Pencil :size="13" />
            </button>
            <button class="icon-btn h-6 w-6" title="删除" @click="deleteAccount(a)">
              <Trash2 :size="13" />
            </button>
          </div>
        </div>
        <div class="mt-1.5">
          <PermissionCapsules
            :model-value="a.permissions"
            :disabled="pendingId === a.id"
            @update:model-value="(v) => togglePermissions(a, v)"
          />
        </div>
      </div>
    </template>
  </SettingsPanel>
</template>
