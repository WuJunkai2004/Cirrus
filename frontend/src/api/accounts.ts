import { http } from './client'
import type { AccountCreateRequest, AccountDto, AccountList, AccountView, OkResult } from './types'

/** 账号（名字 + 密码 + 根文件夹 + 权限）的增删改；只有本机 / 主人会话能用 */
export const accountsApi = {
  list: () => http.get<AccountList>('/api/system/accounts'),
  // 创建与更新在后端是同一个请求体 AccountDto
  create: (body: AccountCreateRequest) => http.post<AccountView, AccountDto>('/api/system/accounts', body),
  update: (id: string, body: AccountDto) => http.put<AccountView, AccountDto>(`/api/system/accounts/${id}`, body),
  remove: (id: string) => http.del<OkResult>(`/api/system/accounts/${id}`),
}
