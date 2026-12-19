import { defineStore } from 'pinia'
import type { Permission, SessionInfo } from '../api/types'
import type { TabKind } from './tabs'

/**
 * 会话身份（`GET /api/auth/status` 的 `session` 字段）。
 *
 * 远程访问有两种身份：主人（访问密码，全权限）与账号（按权限受限，且只能看到
 * 自己「根文件夹」内的东西）；本机直连恒为主人。旧后端 / 旧 mock 没有这个字段
 * （info 为 null）→ 当作全权限、根为 `/`，本机与主人会话的界面与原来完全一样。
 * 权限只决定前端隐藏哪些入口，真正的强制在后端。
 */
export const useSessionStore = defineStore('session', {
  state: () => ({
    info: null as SessionInfo | null,
  }),
  getters: {
    /** 可见范围的顶（云盘路径）；未拿到会话信息时为 `/` */
    root(state): string {
      const r = state.info?.root
      return r && r.startsWith('/') ? r : '/'
    },
    /** 本机 / 主人（或旧后端没有会话信息）：全权限，不走根文件夹限定 */
    isOwner(state): boolean {
      return !state.info || state.info.kind === 'local' || state.info.kind === 'owner'
    },
    /** 是否账号会话 */
    isAccount(state): boolean {
      return state.info?.kind === 'account'
    },
    /** 账号会话且根不是 `/`：文件浏览要走根文件夹限定（起始路径、上级到根停住等） */
    scoped(state): boolean {
      return state.info?.kind === 'account' && !!state.info.root && state.info.root !== '/'
    },
    /** 是否拥有某权限（非账号恒真） */
    can(): (p: Permission) => boolean {
      const info = this.info
      return (p) => this.isOwner || (info?.permissions.includes(p) ?? false)
    },
    /** 页面种类对当前会话是否可见（侧栏显隐与标签页收敛共用同一份判定） */
    kindVisible(): (kind: TabKind) => boolean {
      return (kind) => {
        if (this.isOwner) return true
        // 账号会话一律没有：设置页、同步页
        if (kind === 'settings' || kind === 'sync') return false
        // 回收站（还原 / 彻底删除）要删除权限；根文件夹不是 / 的账号没有回收站
        // （回收站条目没有路径，后端没法按根过滤，一律拒绝——不显示入口，免得点开是报错）
        if (kind === 'recycle') return this.can('web-delete') && !this.scoped
        return true
      }
    },
  },
  actions: {
    /** 状态接口返回后接管会话信息；字段缺失（旧后端 / 旧 mock）传 null = 全权限、根为 `/` */
    adopt(info: SessionInfo | null) {
      this.info = info
    },
  },
})
