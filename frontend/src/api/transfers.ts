import { http, enc } from './client'
import type { TransferList } from './types'

export const transfersApi = {
  list: () => http.get<TransferList>('/api/transfers'),
  cancel: (taskId: string) => http.del<{ ok?: boolean }>(`/api/transfers/${enc(taskId)}`),
}
