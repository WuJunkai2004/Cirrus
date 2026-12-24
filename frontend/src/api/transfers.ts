import { http } from './client'
import type { CancelResult, IdRequest, TransferList } from './types'

export const transfersApi = {
  list: () => http.get<TransferList>('/api/transfers'),
  cancel: (body: IdRequest) => http.post<CancelResult, IdRequest>('/api/transfers/cancel', body),
}
