<script setup lang="ts">
import { ref } from 'vue'
import { Check, LoaderCircle } from 'lucide-vue-next'
import { accountsApi } from '../../api/accounts'
import type { AccountCreateRequest, AccountUpdateRequest, Permission } from '../../api/types'
import { useDialogsStore, type AccountRequest } from '../../stores/dialogs'
import GlassModal from '../common/GlassModal.vue'
import PermissionCapsules from '../settings/PermissionCapsules.vue'

const props = defineProps<{ req: AccountRequest }>()

const dialogs = useDialogsStore()

const saving = ref(false)
const name = ref(props.req.account?.name ?? '')
const password = ref('')
const root = ref(props.req.account?.root ?? '/')
/** 本地编辑的权限，随「保存」一起提交；新建默认只给 WebDAV 读 */
const permissions = ref<Permission[]>(
  props.req.account ? [...props.req.account.permissions] : ['dav-read'],
)

/** 打开「选择云端文件夹」，叠在本对话框上面；选定后填回根文件夹 */
function pickRoot() {
  dialogs.open({
    kind: 'picker',
    title: '选择云端文件夹',
    // 从已保存的根文件夹开始找（新建时是云盘根目录）：输入框里手敲的路径可能还不存在，
    // 选择器打不开一个不存在的目录
    initial: props.req.account?.root || '/',
    submit: (dir) => {
      root.value = dir
    },
  })
}

/** 编辑时密码留空 = 不改；失败（校验不通过等）保持对话框打开，原因已由 client 弹 toast */
async function save() {
  if (saving.value) return
  saving.value = true
  try {
    if (props.req.account) {
      const body: AccountUpdateRequest = {
        name: name.value.trim(),
        root: root.value.trim(),
        permissions: [...permissions.value],
      }
      if (password.value) body.password = password.value
      await accountsApi.update(props.req.account.id, body)
    } else {
      const body: AccountCreateRequest = {
        name: name.value.trim(),
        password: password.value,
        root: root.value.trim(),
        permissions: [...permissions.value],
      }
      await accountsApi.create(body)
    }
    await props.req.saved()
    // 收尾只关自己这一层（同 ConfirmDialog）
    dialogs.close(props.req)
  } catch {
    /* 保持打开便于修改 */
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <GlassModal :open="true" :title="req.account ? '编辑账号' : '添加账号'" @close="dialogs.close()">
    <div class="flex flex-col gap-3">
      <div>
        <div class="text-xs text-dim">名称</div>
        <input
          v-model="name"
          type="text"
          class="input input-sm mt-1 h-7 min-h-0 w-full rounded-[0.625rem] text-xs"
          :disabled="saving"
        />
      </div>
      <div>
        <div class="text-xs text-dim">密码</div>
        <div class="relative mt-1">
          <input
            v-model="password"
            type="password"
            autocomplete="new-password"
            class="input input-sm h-7 min-h-0 w-full rounded-[0.625rem] text-xs"
            :disabled="saving"
          />
          <Check
            v-if="req.account?.password_set"
            :size="14"
            class="pointer-events-none absolute top-1/2 right-2.5 -translate-y-1/2 text-success"
          />
        </div>
      </div>
      <div>
        <div class="text-xs text-dim">根文件夹</div>
        <div class="mt-1 flex gap-2">
          <input
            v-model="root"
            type="text"
            class="input input-sm h-7 min-h-0 w-full rounded-[0.625rem] font-mono text-xs"
            :disabled="saving"
          />
          <button class="btn btn-ghost btn-sm rounded-[0.625rem]" :disabled="saving" @click="pickRoot">
            选择
          </button>
        </div>
      </div>
      <div>
        <div class="text-xs text-dim">权限</div>
        <div class="mt-1.5">
          <PermissionCapsules v-model="permissions" :disabled="saving" />
        </div>
      </div>
    </div>
    <template #footer>
      <button class="btn btn-ghost btn-sm rounded-[0.625rem]" :disabled="saving" @click="dialogs.close()">
        取消
      </button>
      <button class="btn btn-primary btn-sm rounded-[0.625rem]" :disabled="saving" @click="save">
        <LoaderCircle v-if="saving" :size="14" class="animate-spin" />
        保存
      </button>
    </template>
  </GlassModal>
</template>
