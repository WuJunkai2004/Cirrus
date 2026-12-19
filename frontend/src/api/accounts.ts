import { http } from './client'
import type { AccountCreateRequest, AccountList, AccountUpdateRequest, AccountView } from './types'

/** 账号（名字 + 密码 + 根文件夹 + 权限）的增删改；只有本机 / 主人会话能用 */
export const accountsApi = {
  list: () => http.get<AccountList>('/api/system/accounts'),
  create: (body: AccountCreateRequest) => http.post<AccountView>('/api/system/accounts', body),
  update: (id: string, body: AccountUpdateRequest) =>
    http.put<AccountView>(`/api/system/accounts/${id}`, body),
  remove: (id: string) => http.del<{ ok: boolean }>(`/api/system/accounts/${id}`),
}
