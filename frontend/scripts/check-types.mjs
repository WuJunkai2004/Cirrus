#!/usr/bin/env node
/**
 * 类型严格化检查：逐行扫 `src/` 下的 .ts / .vue，禁掉绕过类型系统的写法——显式 `any`、
 * 裸 `object`、双重断言 `as unknown as`、压掉编译器的 `@ts-ignore` 一族、非空断言 `x!`。
 * 这些写法会让「编译通过」不再等于「类型对得上」；接口类型已全部由 Rust 契约生成，
 * 这道闸门守住它不被一点点绕回去。
 *
 * 怎么跑：`node scripts/check-types.mjs`（build 与 verify 的第一步）。有违规逐条打印
 * 「路径:行号  规则名  行内容」并汇总计数、非零退出；无违规打印通过行、退出 0。
 *
 * 匹配位置：.vue 先剔 HTML 注释（`<!--` 到 `-->`，可跨行；里面的 `{{ }}` / `:x="…"` 不会
 * 提前结束它），再还原模板表达式（`{{ }}` 与 `:` / `@` / `v-` / `#` 绑定的值是真代码），
 * 最后剔除字符串与 JS 注释，规则在代码骨架上匹配——中文注释、UI 文案里的 any 这类词不算。
 * `@ts-*` 指令只活在注释里，是唯一在「留注释、去字符串」文本上匹配的规则：字符串里的不算
 * （只是碰巧同形），JS 注释里随口提到分不清是不是生效的指令，一律算（刻意的取舍）。
 *
 * 怎么加规则：往 RULES 加一条 `{ name, re, onComments? }`；`onComments: true` 表示在
 * 「留注释、去字符串」的文本上匹配（给只出现在注释里的指令用）。
 *
 * 已知漏报 / 误报面（按行扫描的代价；有人问「为什么这个没报 / 为什么那个报了」看这里）：
 * - 模板字符串整段剔除，里面的 `${…}` 表达式也不查（如 `${foo!.bar}`）；跨行模板字符串
 *   从第二行起会被当代码看。
 * - 非空断言只认「标识符 / `)` / `]` 紧跟 `!` 再接 `.` `[` `(`」这一种形状：`let el!: T`、
 *   `return foo!`、`!` 之后换行再取用的都不报。
 * - any / object 不报的写法位置：条件类型的真分支（`T extends X ? any : never`）、
 *   `satisfies any`、元组元素 `[any]`、`x is any`、`?? any`。
 * - `as unknown as` 断成两行的不报。
 * - .vue 的 JS 字符串里恰好有 `<!-- … -->` 的那一段会跟着被剔掉（HTML 注释是朴素扫描，
 *   不看字符串边界）。
 * - 已知会误报的：值位叫 `object` 的标识符（`{ a, object }`）、正则字面量里恰好像类型位
 *   （`/: object/`）、.vue 模板的文本节点当代码看（文案里像类型位的写法，如「类型: any」）。
 *
 * 另有一项自检：扫到文件末尾还停在注释里（`<!--` 或 `/*` 没有配对的结束符，多半是字符串 /
 * 文案里碰巧出现的），其后的内容根本没被检查——按违规「未闭合注释」报出来，不让它悄悄免检。
 */
import { readFileSync, readdirSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const frontendDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const srcDir = path.join(frontendDir, 'src')

/** 生成产物不参与检查（gen-api 从 Rust 契约生成，不许手改） */
const EXCLUDED = new Set(['src/api/contract.generated.ts', 'src/api/contract.schema.json'])

/**
 * 规则表。any / object 只在类型位匹配：前面是 `:` `=` `|` `&` `<` `>` `,`（要求后面不是
 * `:`，对象字面量的键不算），或前面是 `as` / `keyof` / `extends`（这几个要防「cast any」
 * 这类英文词误伤，前面不能是标识符字符）。
 */
const RULES = [
  {
    name: '显式 any',
    re: /(?:(?:[:|&<>=]|,)\s*any(?!\s*:)(?![\w$])|(?<![\w$])(?:as|keyof|extends)\s*any(?![\w$]))/,
  },
  {
    name: '裸 object',
    re: /(?:(?:[:|&<>=]|,)\s*object(?!\s*:)(?![\w$])|(?<![\w$])(?:as|keyof|extends)\s*object(?![\w$]))/,
  },
  { name: '双重断言', re: /\bas\s+unknown\s+as\b/ },
  { name: '压掉编译器', re: /@(?:ts-ignore|ts-expect-error|ts-nocheck)\b/, onComments: true },
  // 标识符 / `)` / `]` 紧跟 `!` 再接 `.` `[` `(`：`!=` / `!==` 与取反 `!x` 都不在这个形状里
  { name: '非空断言', re: /[\w$\])]![.([]/ },
]

/** .vue 模板里的绑定表达式是真代码，先还原出来免得被当文案剔除；普通属性值（title="关闭"）不动 */
function unwrapVueTemplate(line) {
  return line
    .replace(/\{\{([\s\S]*?)\}\}/g, ' $1 ')
    .replace(/(?<=\s|^)(?:v-[\w:[\].-]+|[:@#][\w:.[\]-]+)=(?:"([^"]*)"|'([^']*)')/g, ' $1$2 ')
}

/** .vue 模板里的 HTML 注释（<!-- 到 -->，可跨行）不算代码。朴素扫描：内容到第一个 `-->` 为止，
 *  注释里的 {{ }} / :x="…" 不会让它提前结束；先于模板表达式还原跑，注释内容不会被当绑定提取。 */
function stripHtmlComments(line, inComment) {
  let out = ''
  let from = 0
  for (;;) {
    if (inComment) {
      const end = line.indexOf('-->', from)
      if (end === -1) return [out, true]
      inComment = false
      from = end + 3
      out += ' '
      continue
    }
    const start = line.indexOf('<!--', from)
    if (start === -1) return [out + line.slice(from), false]
    out += line.slice(from, start)
    inComment = true
    from = start + 4
  }
}

/**
 * 一趟扫描产出两份文本（块注释跨行由 inBlock 衔接）：
 * - code：JS 注释与字符串都剔除的代码骨架，规则 1/2/3/5 在它上面匹配；
 * - kept：字符串剔除、JS 注释原文保留，「压掉编译器」在它上面匹配（指令只活在注释里，
 *   字符串里的 @ts-ignore 只是碰巧同形，不算）。
 */
function stripLine(line, inBlock) {
  let code = ''
  let kept = ''
  let i = 0
  const n = line.length
  // 块注释里的空行：下面的循环对空行不进循环体，不在这里接住的话注释状态会在这一行丢掉
  if (inBlock && i >= n) return [code, kept, true]
  while (i < n) {
    if (inBlock) {
      const end = line.indexOf('*/', i)
      if (end === -1) return [code, kept + line.slice(i), true]
      code += ' '
      kept += line.slice(i, end + 2)
      inBlock = false
      i = end + 2
      continue
    }
    const ch = line[i]
    if (ch === '/' && line[i + 1] === '/') return [code + ' ', kept + line.slice(i), false]
    if (ch === '/' && line[i + 1] === '*') {
      const end = line.indexOf('*/', i + 2)
      if (end === -1) return [code, kept + line.slice(i), true]
      code += ' '
      kept += line.slice(i, end + 2)
      i = end + 2
      continue
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      i++
      while (i < n && line[i] !== ch) i += line[i] === '\\' ? 2 : 1
      i++
      code += ' '
      kept += ' '
      continue
    }
    code += ch
    kept += ch
    i++
  }
  return [code, kept, false]
}

/** src/ 下要检查的文件：.ts / .vue 全部（含子目录与 workers/），生成产物除外；按路径排序输出稳定 */
function collectFiles(dir) {
  const files = []
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) files.push(...collectFiles(path.join(dir, entry.name)))
    else if (/\.(?:ts|vue)$/.test(entry.name)) files.push(path.join(dir, entry.name))
  }
  return files.sort()
}

const toPosix = (p) => p.split(path.sep).join('/')
const files = collectFiles(srcDir).filter((f) => !EXCLUDED.has(toPosix(path.relative(frontendDir, f))))
const violations = []

for (const file of files) {
  const rel = toPosix(path.relative(frontendDir, file))
  const isVue = file.endsWith('.vue')
  let inHtml = false
  let inBlock = false
  const lines = readFileSync(file, 'utf8').split(/\r?\n/)
  for (const [idx, raw] of lines.entries()) {
    const [noHtml, nextInHtml] = isVue ? stripHtmlComments(raw, inHtml) : [raw, inHtml]
    inHtml = nextInHtml
    const [code, kept, nextInBlock] = stripLine(isVue ? unwrapVueTemplate(noHtml) : noHtml, inBlock)
    inBlock = nextInBlock
    for (const rule of RULES) {
      if (rule.re.test(rule.onComments ? kept : code)) {
        violations.push(`${rel}:${idx + 1}  ${rule.name}  ${raw.trim()}`)
      }
    }
  }
  // 扫到文件末尾还停在注释里：其后的内容没被检查，按违规报出来（见文件头的「自检」）
  const last = lines.length - (lines.at(-1) === '' ? 1 : 0)
  if (inHtml) violations.push(`${rel}:${last}  未闭合注释  <!-- 没有配对的 -->，其后的内容没被检查`)
  if (inBlock) violations.push(`${rel}:${last}  未闭合注释  /* 没有配对的 */，其后的内容没被检查`)
}

if (violations.length > 0) {
  for (const v of violations) console.log(v)
  console.error(`${violations.length} 处违规，类型检查未通过`)
  process.exit(1)
}
console.log(`类型严格化检查通过（${files.length} 个文件）`)
