/** 打开中的弹窗栈：Esc 只关最上面一层（判定逻辑只有这一份，入口统一在 GlassModal） */
const stack: symbol[] = []

/** 弹窗打开时入栈；返回幂等的出栈函数 */
export function pushModal(entry: symbol): () => void {
  stack.push(entry)
  let done = false
  return () => {
    if (done) return
    done = true
    const i = stack.indexOf(entry)
    if (i >= 0) stack.splice(i, 1)
  }
}

/** 该弹窗是否是最上面一层（没有比它更晚打开的弹窗） */
export function isTopModal(entry: symbol): boolean {
  return stack[stack.length - 1] === entry
}

/** 当前是否有打开中的弹窗（底下的视图据此让出键盘快捷键） */
export function hasOpenModal(): boolean {
  return stack.length > 0
}
