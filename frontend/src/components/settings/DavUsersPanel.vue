<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { KeyRound, Lock, Pencil, Plus, Trash2 } from 'lucide-vue-next'
import { systemApi } from '../../api/system'
import type { WebdavStatus, WebdavUser } from '../../api/types'
import { useDialogsStore } from '../../stores/dialogs'
import SettingsPanel from './SettingsPanel.vue'
import SettingsRow from './SettingsRow.vue'

const dialogs = useDialogsStore()

const wd = ref<WebdavStatus | null>(null)
const loading = ref(true)

async function load() {
  try {
    wd.value = await systemApi.webdav()
  } catch {
    wd.value = null
  } finally {
    loading.value = false
  }
}

onMounted(load)

/** 打开添加 / 编辑账号对话框（user 缺省 = 新建）；保存成功后重拉设置刷新列表 */
function openUserDialog(user?: WebdavUser) {
  dialogs.open({
    kind: 'webdavUser',
    user,
    saved: () => load(),
  })
}

function deleteUser(u: WebdavUser) {
  dialogs.open({
    kind: 'confirm',
    title: '删除账号',
    message: `删除账号「${u.name}」？`,
    detail: '持有该账号的客户端将无法登录。',
    confirmText: '删除',
    danger: true,
    submit: async () => {
      await systemApi.deleteWebdavUser(u.id)
      await load()
    },
  })
}
</script>

<template>
  <SettingsPanel group="dav-users" title="账号" :icon="KeyRound">
    <template #actions>
      <button class="btn btn-ghost btn-sm rounded-[0.625rem]" @click="openUserDialog()">
        <Plus :size="14" />
        添加账号
      </button>
    </template>

    <div v-if="loading" data-settings-row class="py-2 text-xs text-faint">读取设置…</div>
    <div v-else-if="!wd" data-settings-row class="py-2 text-xs text-faint">后端不可达</div>
    <template v-else>
      <!-- 开启服务需要至少一个账号；没启用服务也能先建 -->
      <div v-if="!wd.users.length" data-settings-row class="py-2 text-xs text-faint">没有账号</div>
      <SettingsRow v-for="u in wd.users" :key="u.id">
        <template #label>
          <span class="min-w-0 truncate font-mono">{{ u.name }}</span>
        </template>
        <span class="min-w-0 truncate text-faint" :title="u.root">{{ u.root }}</span>
        <Lock v-if="u.read_only" :size="13" class="shrink-0 text-faint" title="只读" />
        <button class="icon-btn h-6 w-6" title="编辑" @click="openUserDialog(u)">
          <Pencil :size="13" />
        </button>
        <button class="icon-btn h-6 w-6" title="删除" @click="deleteUser(u)">
          <Trash2 :size="13" />
        </button>
      </SettingsRow>
    </template>
  </SettingsPanel>
</template>
