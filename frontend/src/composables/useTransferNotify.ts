import { watch } from 'vue'
import { useSettingsStore } from '../stores/settings'
import { useTransferStore } from '../stores/transfer'

/** 单个任务在快照里的状态分类 */
type TaskState = 'active' | 'done' | 'failed' | 'cancelled'

function stateOf(t: { done: boolean; failed: boolean; cancelled: boolean }): TaskState {
  return t.done ? 'done' : t.failed ? 'failed' : t.cancelled ? 'cancelled' : 'active'
}

/**
 * 传输完成的系统通知（只观察，不改 transfer store）：
 * 任务从进行中变为完成 / 失败时计数，2 秒内合并成一条通知；
 * 仅在页面不可见、设置开启且权限已授予时发送，点击通知回到窗口。
 */
export function startTransferNotify(): void {
  const transfer = useTransferStore()
  const settings = useSettingsStore()

  /** taskId → 上次快照的状态 */
  const prev = new Map<string, TaskState>()
  let primed = false
  let timer = 0
  const pending = { done: 0, failed: 0 }

  watch(
    () => transfer.tasks.map((t) => ({ id: t.id, state: stateOf(t) })),
    (snap) => {
      if (!primed) {
        // 首次快照只建立基线：启动时就已经结束的任务不通知
        primed = true
        for (const t of snap) prev.set(t.id, t.state)
        return
      }
      const seen = new Set<string>()
      for (const t of snap) {
        seen.add(t.id)
        const before = prev.get(t.id) ?? 'active'
        prev.set(t.id, t.state)
        if (before !== 'active' || t.state === 'active') continue
        // 已取消是用户主动操作，不计入
        if (t.state === 'done') pending.done += 1
        else if (t.state === 'failed') pending.failed += 1
      }
      for (const id of prev.keys()) {
        if (!seen.has(id)) prev.delete(id)
      }
      if ((pending.done > 0 || pending.failed > 0) && !timer) {
        timer = window.setTimeout(flush, 2000)
      }
    },
  )

  /** 合并窗口结束：尽量短的文案，同 tag 通知自动替换上一条 */
  function flush() {
    timer = 0
    const { done, failed } = pending
    pending.done = 0
    pending.failed = 0
    if (!done && !failed) return
    if (!document.hidden || !settings.transferNotify || Notification.permission !== 'granted') return
    const body =
      done && failed ? `${done} 个完成，${failed} 个失败` : done ? `${done} 个传输完成` : `${failed} 个传输失败`
    const n = new Notification('Cirrus', { body, tag: 'cirrus-transfer' })
    n.onclick = () => window.focus()
  }
}
