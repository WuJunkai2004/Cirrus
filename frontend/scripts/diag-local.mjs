// 一次性端到端：下载到本机文件夹（单文件 / 同名跳过 / 覆盖 / 目录 / 校验）+ 系统选择器（互斥 / 选择 / 取消，需人在场）
// 对云端只读；写操作只落在本机临时目录里。
// 前置：调试服务运行在 13900 且已登录。
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const API = process.env.CIRRUS_API ?? 'http://127.0.0.1:13900'
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const results = []
const check = (name, ok, detail = '') => {
  results.push(ok)
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? '  ' + detail : ''}`)
}
const api = async (method, path, body, timeout = 30_000) => {
  const res = await fetch(API + path, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(timeout),
  })
  let json = null
  try {
    json = await res.json()
  } catch {
    /* 非 JSON */
  }
  return { status: res.status, json }
}
const waitTransfer = async (id, timeoutMs = 300_000) => {
  const t0 = Date.now()
  while (Date.now() - t0 < timeoutMs) {
    const all = (await api('GET', '/api/transfers')).json ?? []
    const t = Array.isArray(all) ? all.find((x) => x.id === id) : null
    if (t && ['finished', 'failed', 'cancelled'].includes(t.status)) return t
    await sleep(1000)
  }
  return { status: 'timeout' }
}
const listCloud = async (dir) =>
  (await api('GET', `/api/files/list?path=${encodeURIComponent(dir)}&page=1&page_size=500`)).json?.items ?? []

const local = mkdtempSync(join(tmpdir(), 'cirrus-local-diag-'))
const stray = (dir) => readdirSync(dir).filter((n) => n.startsWith('.cirrus-'))
const walk = (dir, out = []) => {
  for (const n of readdirSync(dir)) {
    const p = join(dir, n)
    if (statSync(p).isDirectory()) walk(p, out)
    else out.push(p)
  }
  return out
}

try {
  // 选一个最小的文件和一个最小的目录做样本（只读）
  const files = (await listCloud('/手机图片')).filter((i) => i.kind === 'file').sort((a, b) => a.size - b.size)
  const sample = files[0]
  let sampleDir = null
  let dirCount = Infinity
  for (const d of (await listCloud('/手机图片')).filter((i) => i.kind === 'dir')) {
    const items = await listCloud(`/手机图片/${d.name}`)
    if (items.length && items.length < dirCount && items.every((i) => i.kind === 'file')) {
      dirCount = items.length
      sampleDir = d
    }
  }
  const remote = `/手机图片/${sample.name}`

  console.log('[A 下载单个文件]')
  const dl = async (paths, localDir, overwrite, timeout) =>
    api('POST', '/api/downloads/local', { paths, local_dir: localDir, overwrite }, timeout)
  let r = await dl([remote], local, false)
  check(
    '创建任务 → 200 + task_id',
    r.status === 200 && typeof r.json?.task_id === 'string',
    `${r.status} ${JSON.stringify(r.json)}`
  )
  let t = r.json?.task_id ? await waitTransfer(r.json.task_id) : { status: '?' }
  check('任务成功', t.status === 'finished', JSON.stringify({ status: t.status, error: t.error, note: t.note }))
  const got = join(local, sample.name)
  check(
    '文件落盘且大小一致',
    existsSync(got) && statSync(got).size === sample.size,
    existsSync(got) ? `${statSync(got).size} / ${sample.size}` : '不存在'
  )
  check('没有跳过备注', t.note == null, String(t.note))

  console.log('\n[B 同名跳过]')
  r = await dl([remote], local, false)
  t = await waitTransfer(r.json.task_id)
  check(
    '再次下载：成功 + 备注说明跳过',
    t.status === 'finished' && /1 项已存在/.test(t.note ?? ''),
    JSON.stringify({ status: t.status, note: t.note })
  )

  console.log('\n[C 覆盖]')
  writeFileSync(got, 'corrupted')
  r = await dl([remote], local, true)
  t = await waitTransfer(r.json.task_id)
  check(
    '覆盖下载：成功、大小恢复',
    t.status === 'finished' && statSync(got).size === sample.size,
    `${t.status} ${existsSync(got) ? statSync(got).size : '不存在'}`
  )
  check('没有留下 .cirrus-* 残留', stray(local).length === 0, stray(local).join(', ') || '(无)')

  console.log(
    `\n[D 下载目录]（${sampleDir ? `/手机图片/${sampleDir.name}，${dirCount} 个文件` : '没找到合适的样本目录'}）`
  )
  if (sampleDir) {
    const sub = join(local, 'dir-test')
    mkdirSync(sub, { recursive: true })
    r = await dl([`/手机图片/${sampleDir.name}`], sub, false)
    t = await waitTransfer(r.json.task_id, 600_000)
    check('目录任务成功', t.status === 'finished', JSON.stringify({ status: t.status, error: t.error }))
    const out = join(sub, sampleDir.name)
    check(
      '目录结构与文件数正确',
      existsSync(out) && walk(out).length === dirCount,
      existsSync(out) ? `${walk(out).length} / ${dirCount}` : '不存在'
    )
  } else {
    console.log('SKIP  没找到只含文件的样本目录')
  }

  console.log('\n[E 校验]')
  check('local_dir 不存在 → 400', (await dl([remote], join(local, 'nope'), false)).status === 400)
  check('paths 为空 → 400', (await dl([], local, false)).status === 400)
  check('根目录 → 400', (await dl(['/'], local, false)).status === 400)

  console.log('\n[F 系统选择器]')
  // 这一段会在桌面上弹出系统对话框，需要有人在场操作：默认跳过，CIRRUS_DIALOG_TEST=1 时才跑
  if (process.env.CIRRUS_DIALOG_TEST !== '1') {
    console.log('SKIP  系统选择器（会弹出系统对话框；设置 CIRRUS_DIALOG_TEST=1 并有人在电脑前时才跑）')
  } else {
    const pick = (body, timeout = 60_000) => api('POST', '/api/dialog/pick', body, timeout)
    const pending = pick({ kind: 'folder', title: 'cirrus-diag' })
    await sleep(2500)
    const second = await pick({ kind: 'folder' })
    check('对话框打开时第二个请求立刻 409', second.status === 409, `${second.status} ${second.json?.message ?? ''}`)
    console.log('→ 请在弹出的对话框里选择任意文件夹（60 秒内）')
    const firstRes = await pending
    check(
      '选择一个文件夹 → 返回该路径',
      firstRes.status === 200 && firstRes.json?.paths?.length === 1,
      `${firstRes.status} ${JSON.stringify(firstRes.json?.paths)}`
    )
    const cancelled = pick({ kind: 'folder', title: 'cirrus-diag' })
    console.log('→ 请在弹出的对话框里点取消')
    const cancelRes = await cancelled
    check(
      '取消 → {paths: []}',
      cancelRes.status === 200 && firstRes.json?.paths && cancelRes.json?.paths?.length === 0,
      `${cancelRes.status} ${JSON.stringify(cancelRes.json?.paths)}`
    )
  }
  const bad = await api('POST', '/api/dialog/pick', { kind: 'nope' })
  check('非法 kind → 400', bad.status === 400, String(bad.status))
} finally {
  console.log('\n[G 清理]')
  rmSync(local, { recursive: true, force: true })
  check('本机临时目录已删除', !existsSync(local))
}

const failed = results.filter((x) => !x).length
console.log(`\n合计 ${results.length} 项，失败 ${failed} 项`)
process.exit(failed ? 1 : 0)
