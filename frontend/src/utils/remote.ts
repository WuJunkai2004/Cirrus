/**
 * 远程会话判定。
 *
 * Cirrus 的一部分功能依赖「运行 Cirrus 的那台电脑」的本机桌面与本机文件系统：
 * 系统文件 / 文件夹选择器（POST /api/dialog/pick，对话框弹到那台电脑的桌面上）、
 * 按本机路径上传（POST /api/upload/local）、下载到本机文件夹
 * （POST /api/downloads/local）、打开应用窗口（POST /api/system/open）。
 * 这些接口只对本机回环访问开放；从公网域名或别的机器打开时后端一律拒绝
 * （403 `{code:"local_only"}`）。远程会话里前端把这些入口直接隐藏（不渲染，
 * 不置灰），不让用户点了之后看到报错。
 */

/** 主机名是否为本机（回环名）。大小写不敏感；`[::1]` / `::1` 都算。 */
export function isLocalHostname(hostname: string): boolean {
  // URL 的 hostname 对 IPv6 保留方括号（location.hostname 返回 '[::1]'），先去掉
  const h = hostname.trim().toLowerCase().replace(/^\[/, '').replace(/\]$/, '')
  return h === 'localhost' || h === '::1' || h === '127.0.0.1' || h.endsWith('.localhost')
}

/** 当前页面是否跑在远程会话里（主机名不是本机回环名）。模块加载时算一次。 */
export const isRemoteSession = !isLocalHostname(window.location.hostname)
