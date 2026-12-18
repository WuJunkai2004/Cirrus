<script setup lang="ts">
import { ref } from 'vue'
import { Check, LoaderCircle } from 'lucide-vue-next'
import { systemApi } from '../../api/system'
import type { WebdavUserCreateRequest, WebdavUserUpdateRequest } from '../../api/types'
import { useDialogsStore, type WebdavUserRequest } from '../../stores/dialogs'
import GlassModal from '../common/GlassModal.vue'

const props = defineProps<{ req: WebdavUserRequest }>()

const dialogs = useDialogsStore()

const saving = ref(false)
const name = ref(props.req.user?.name ?? '')
const password = ref('')
const root = ref(props.req.user?.root ?? '/')
const readOnly = ref(props.req.user?.read_only ?? false)

/** 打开「选择云端文件夹」，叠在本对话框上面；选定后填回根文件夹 */
function pickRoot() {
  dialogs.open({
    kind: 'picker',
    title: '选择云端文件夹',
    // 从已保存的根文件夹开始找（新建时是云盘根目录）：输入框里手敲的路径可能还不存在，
    // 选择器打不开一个不存在的目录
    initial: props.req.user?.root || '/',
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
    if (props.req.user) {
      const body: WebdavUserUpdateRequest = {
        name: name.value.trim(),
        root: root.value.trim(),
        read_only: readOnly.value,
      }
      if (password.value) body.password = password.value
      await systemApi.updateWebdavUser(props.req.user.id, body)
    } else {
      const body: WebdavUserCreateRequest = {
        name: name.value.trim(),
        password: password.value,
        root: root.value.trim(),
        read_only: readOnly.value,
      }
      await systemApi.createWebdavUser(body)
    }
    // 增删改会让后端重启监听（运行中时）：重拉设置刷新 running / error / urls 与列表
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
  <GlassModal :open="true" :title="req.user ? '编辑子用户' : '添加子用户'" @close="dialogs.close()">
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
            v-if="req.user?.password_set"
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
      <label class="flex items-center gap-2 text-xs">
        <input
          v-model="readOnly"
          type="checkbox"
          class="checkbox checkbox-sm checkbox-primary"
          :disabled="saving"
        />
        只读
      </label>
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
