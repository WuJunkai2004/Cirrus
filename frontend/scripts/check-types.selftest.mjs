#!/usr/bin/env node
/**
 * 类型闸门的变异自测。check-types.mjs 是行级正则，改一个字符就可能让它漏报或误报，而「现有代码
 * 零违规」证明不了它还灵（出过两次：块注释里的空行让注释状态丢掉；HTML 注释没闭合时后面的内容
 * 悄悄免检——两次都是「现有代码通过」的）。这里把 src/ 与闸门脚本本身复制到系统临时目录，逐个
 * 写入探针文件再跑闸门，断言「该报的报、不该报的不报、报在第几行」。
 *
 * 怎么跑：`node scripts/check-types.selftest.mjs`（改 check-types.mjs 之后必跑，约十秒）。
 * 不动仓库里的任何文件：探针只写进临时目录，跑完整个目录删掉。
 *
 * 怎么加用例：往 CASES 加一条 `[说明, 'ts' | 'vue', 文件内容, 期望, 期望行号]`。
 * - 期望是一个规则名数组（不报写 null）；期望行号可省，给了就断言每一条都报在这一行。
 * - `'miss'` 是已知漏报面（预期不报）、`'fp'` 是已知误报面（预期报）：只记录、不计失败，
 *   但行为变了会提醒——它们与 check-types.mjs 头部的「已知漏报 / 误报面」清单一一对应，
 *   那里每写一条，这里就得有一条盯着。
 */
import { spawnSync } from 'node:child_process'
import { cpSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const frontendDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const GATE = 'scripts/check-types.mjs'
/** 与 check-types.mjs 的 RULES 一致（另加自检那一条） */
const NAMES = ['显式 any', '裸 object', '双重断言', '压掉编译器', '非空断言', '未闭合注释']

const VUE_SCRIPT = '<script setup lang="ts">\n'
const CASES = [
  // ---------- .ts 应报：显式 any ----------
  [': any', 'ts', 'let x: any\n', ['显式 any']],
  ['冒号后无空格', 'ts', 'let x:any\n', ['显式 any']],
  ['Array<any>', 'ts', 'const a: Array<any> = []\n', ['显式 any']],
  ['Promise<any>', 'ts', 'const p: Promise<any> = null\n', ['显式 any']],
  ['any[]', 'ts', 'const l: any[] = []\n', ['显式 any']],
  ['as any', 'ts', 'const y = x as any\n', ['显式 any']],
  ['type A = any', 'ts', 'type A = any\n', ['显式 any']],
  ['keyof any', 'ts', 'type K = keyof any\n', ['显式 any']],
  ['extends any', 'ts', 'type B = T extends any ? 1 : 0\n', ['显式 any']],
  ['函数类型的返回值', 'ts', 'type F = (n: number) => any\n', ['显式 any']],
  ['联合 | any', 'ts', 'type U = string | any\n', ['显式 any']],
  ['交叉 & any', 'ts', 'type I = string & any\n', ['显式 any']],
  ['参数位', 'ts', 'const h = (e: any) => e\n', ['显式 any']],
  ['泛型实参 <T, any>', 'ts', 'type G = Foo<T, any>\n', ['显式 any']],
  // ---------- .ts 应报：裸 object ----------
  ['type O = object', 'ts', 'type O = object\n', ['裸 object']],
  ['Record<string, object>', 'ts', 'const r: Record<string, object> = {}\n', ['裸 object']],
  ['as object', 'ts', 'const o = x as object\n', ['裸 object']],
  ['object | null', 'ts', 'type N = object | null\n', ['裸 object']],
  ['Partial<object>', 'ts', 'type P = Partial<object>\n', ['裸 object']],
  // ---------- .ts 应报：其余三种 ----------
  ['as unknown as', 'ts', 'const z = x as unknown as string\n', ['双重断言']],
  ['@ts-ignore', 'ts', '// @ts-ignore\n', ['压掉编译器']],
  ['@ts-expect-error', 'ts', '// @ts-expect-error\n', ['压掉编译器']],
  ['@ts-nocheck（块注释）', 'ts', '/* @ts-nocheck */\n', ['压掉编译器']],
  ['foo!.bar', 'ts', 'const v = foo!.bar\n', ['非空断言']],
  ['foo![0]', 'ts', 'const v = foo![0]\n', ['非空断言']],
  ['foo!(1)', 'ts', 'const v = foo!(1)\n', ['非空断言']],
  ['(x)!.y', 'ts', 'const v = (x)!.y\n', ['非空断言']],
  ['arr[0]!.y', 'ts', 'const v = arr[0]!.y\n', ['非空断言']],
  ['fn()!.x', 'ts', 'const v = fn()!.x\n', ['非空断言']],
  // ---------- .ts：组合 ----------
  ['一行多个违规各报一次', 'ts', 'const a: any = b as object\n', ['显式 any', '裸 object']],
  ['跨行块注释之后的代码仍被查', 'ts', '/* 说明\n   继续 */ let x: any\n', ['显式 any']],
  // ---------- .ts 不应报 ----------
  ['注释里的 any / object', 'ts', '// 说明：any 与 object 都不许用\n', null],
  ['字符串 any object', 'ts', "const s = 'any object'\n", null],
  ['字符串里的 "x: any"', 'ts', 'const s = "x: any"\n', null],
  ['模板字符串里的 x: any', 'ts', 'const s = `x: any`\n', null],
  ['对象字面量的键', 'ts', 'const o = { object: 1, any: 2 }\n', null],
  ['!== 与 !=', 'ts', 'if (a !== b && c != d) {}\n', null],
  ['取反 !x', 'ts', 'const ok = !ready\n', null],
  ['unknown 是允许的', 'ts', 'type U = Record<string, unknown>\n', null],
  ["typeof x === 'object'", 'ts', "if (typeof x === 'object') {}\n", null],
  ['as unknown（单个）', 'ts', 'const r = (await res.json()) as unknown\n', null],
  ['合法代码后面的行内注释', 'ts', 'const x = 1 // : any 只是说明\n', null],
  ['对象展开后面的键', 'ts', 'const o = { ...rest, object: 1 }\n', null],
  ['字符串里的 CSS', 'ts', "const css = '.a { object-fit: cover }'\n", null],
  ['带 any / object 的标识符', 'ts', 'const many = 1\nconst objects = 2\nconst AnyObject = 3\n', null],
  ['JSDoc @param', 'ts', '/** @param {unknown} x 说明 */\nfunction f(x) {}\n', null],
  ['字符串里的 // 与 @ts-ignore', 'ts', "const s = '// @ts-ignore 不是指令'\n", null],
  ['类名 HTMLElement', 'ts', 'let el: HTMLElement | null = null\n', null],
  ['值位叫 any 的变量', 'ts', 'const any = 1\nconsole.log(any)\n', null],
  // ---------- .vue 应报：模板表达式与 script ----------
  ['插值里 as any', 'vue', '<template><span>{{ (x as any).y }}</span></template>\n', ['显式 any']],
  ['绑定里非空断言', 'vue', '<template><span :class="foo!.bar">x</span></template>\n', ['非空断言']],
  ['v-if 里 as any', 'vue', '<template><div v-if="(item as any).ok">x</div></template>\n', ['显式 any']],
  [
    '@click 里双重断言',
    'vue',
    '<template><div @click="(e as unknown as string).length">x</div></template>\n',
    ['双重断言'],
  ],
  ['script 段 : any', 'vue', VUE_SCRIPT + 'let x: any\n</script>\n', ['显式 any']],
  ['script 段 as object', 'vue', VUE_SCRIPT + 'const e = {} as object\n</script>\n', ['裸 object']],
  ['#slot 绑定里 as any', 'vue', '<template><div #default="p as any">x</div></template>\n', ['显式 any']],
  ['v-for 里 as any', 'vue', '<template><li v-for="i in (list as any)">x</li></template>\n', ['显式 any']],
  // ---------- .vue 不应报 ----------
  ['模板文案 object', 'vue', '<template><span title="关闭">对象 object</span></template>\n', null],
  ['插值里取反', 'vue', "<template><span>{{ !ready ? 'a' : 'b' }}</span></template>\n", null],
  ['绑定里取反', 'vue', '<template><button :disabled="!can">x</button></template>\n', null],
  ['插值里 !==', 'vue', '<template><span>{{ a !== b }}</span></template>\n', null],
  ['模板文案含 // 与 any', 'vue', '<template><p>http://127.0.0.1:13900/dav/ 的 any</p></template>\n', null],
  ['script 段字符串', 'vue', VUE_SCRIPT + "const s = 'x: any'\n</script>\n", null],
  ['script 段注释', 'vue', VUE_SCRIPT + '// any object 说明\n</script>\n', null],
  [
    'style 段 object-fit / !important',
    'vue',
    '<style scoped>\n.a { object-fit: cover; color: red !important; }\n</style>\n',
    null,
  ],
  ['绑定里的模板字符串含 any', 'vue', '<template><div :title="`共 ${n} any`">x</div></template>\n', null],
  ['文案里的半角叹号（中文）', 'vue', '<template><p>注意! x</p></template>\n', null],
  ['defineProps 泛型', 'vue', VUE_SCRIPT + 'defineProps<{ a: string; b?: number }>()\n</script>\n', null],
  ['英文文案 + 半角叹号', 'vue', '<template><p>Hello! World</p></template>\n', null],
  // ---------- .vue 的 HTML 注释不算代码 ----------
  ['HTML 注释 x: any', 'vue', '<template><!-- 别写 x: any --><span>x</span></template>\n', null],
  ['HTML 注释 @ts-ignore', 'vue', '<template><!-- 不要 @ts-ignore --><span>x</span></template>\n', null],
  ['HTML 注释 x!.y', 'vue', '<template><!-- x!.y 说明 --><span>x</span></template>\n', null],
  ['HTML 注释 as unknown as', 'vue', '<template><!-- as unknown as 说明 --><span>x</span></template>\n', null],
  ['跨行 HTML 注释', 'vue', '<template>\n<!--\n  说明：x: any\n-->\n<span>x</span>\n</template>\n', null],
  [
    '跨行 HTML 注释后同一行有违规',
    'vue',
    '<template>\n<!--\n  说明：x: any\n-->\n<span>{{ (q as any).z }}</span>\n</template>\n',
    ['显式 any'],
  ],
  ['HTML 注释里的空行', 'vue', '<template><!-- 说明\n\nx: any\n--><span>x</span></template>\n', null],
  ['闭合的 HTML 注释后跟违规', 'vue', '<template><!-- a --><span>{{ (q as any).z }}</span></template>\n', ['显式 any']],
  [
    '同行字符串里 <!-- x --> 之后的代码仍被查',
    'vue',
    VUE_SCRIPT + "const s = '<!-- x -->'\nlet y: object\n</script>\n",
    ['裸 object'],
  ],
  // ---------- 块注释里的空行不能让注释提前结束（出过）----------
  ['块注释里的空行', 'ts', '/* 说明\n\n别写 x: any\n*/\nlet y = 1\n', null],
  ['块注释里有空行、注释后的违规照报', 'ts', '/* 说明\n\nx: any\n*/ let z: object\n', ['裸 object']],
  ['块注释里有空行、注释里的 @ts-ignore 仍算', 'ts', '/* 说明\n\n@ts-ignore\n*/\n', ['压掉编译器']],
  ['块注释里连续多个空行', 'ts', '/*\n\n\n*/ let z: object\n', ['裸 object']],
  ['闭合的块注释后跟违规', 'ts', '/* a */ let x: any\n', ['显式 any']],
  // ---------- 自检：扫到文件末尾还停在注释里，不许悄悄免检（第 5 个元素是期望行号）----------
  ['script 字符串里的 <!-- 没闭合', 'vue', VUE_SCRIPT + "const s = '<!--'\nlet x: any\n</script>\n", ['未闭合注释'], 4],
  ['模板注释没闭合', 'vue', '<template><!-- 说明\n<span>x</span>\n</template>\n', ['未闭合注释'], 3],
  ['模板文案里的 /* 没闭合', 'vue', '<template><p>a /* b</p>\n<span>x</span>\n</template>\n', ['未闭合注释'], 3],
  ['.ts 块注释没闭合', 'ts', '/* 说明\nlet x: any\n', ['未闭合注释'], 2],
  ['文件不以换行结尾时报在实际最后一行', 'ts', '/* 说明\nlet x: any', ['未闭合注释'], 2],
  ['两个注释都闭合', 'vue', '<template><!-- a --><span>x</span><!-- b --></template>\n', null],
  // ---------- 已知漏报面（与 check-types.mjs 头部清单一一对应）----------
  ['模板字符串 ${} 里的非空断言', 'ts', 'const s = `${foo!.bar}`\n', 'miss'],
  ['模板字符串 ${} 里的 any', 'ts', 'const s = `${x as any}`\n', 'miss'],
  ['确定赋值断言 let el!: T', 'ts', 'let el!: HTMLElement\n', 'miss'],
  ['条件类型真分支 ? any :', 'ts', 'type A = T extends X ? any : never\n', 'miss'],
  ['satisfies object', 'ts', 'const a = {} satisfies object\n', 'miss'],
  ['裸 x!（后面不取用）', 'ts', 'return foo!\n', 'miss'],
  ['非空断言后换行再取用', 'ts', 'const v = foo!\n  .bar\n', 'miss'],
  ['元组 [any]', 'ts', 'type T = [any]\n', 'miss'],
  ['as unknown as 断行', 'ts', 'const z = x as unknown\n  as string\n', 'miss'],
  ['is any', 'ts', 'function g(x: unknown): x is any {\n  return true\n}\n', 'miss'],
  // ---------- 已知误报面 ----------
  ['shorthand { object }', 'ts', 'const o = { a, object }\n', 'fp'],
  ['正则字面量 /: object/', 'ts', 'const re = /: object/\n', 'fp'],
  ['模板文案「类型: any」', 'vue', '<template><p>类型: any</p></template>\n', 'fp'],
]

const work = mkdtempSync(path.join(tmpdir(), 'cirrus-check-types-'))
let exitCode = 0
try {
  // 闸门按自己的位置找 frontend 目录，所以连同目录结构一起复制
  const fe = path.join(work, 'frontend')
  cpSync(path.join(frontendDir, 'src'), path.join(fe, 'src'), { recursive: true })
  cpSync(path.join(frontendDir, GATE), path.join(fe, GATE))

  const run = () => {
    const r = spawnSync(process.execPath, [GATE], { cwd: fe, encoding: 'utf8' })
    const found = []
    for (const line of (r.stdout + r.stderr).split(/\r?\n/)) {
      const m = line.match(/^src\/zz-probe\.(?:ts|vue):(\d+)\s{2}(.*)$/)
      if (!m) continue
      const name = NAMES.find((n) => m[2].startsWith(n + '  '))
      found.push(name ? `${name}@${m[1]}` : `??@${m[1]}`)
    }
    return { status: r.status, found, out: r.stdout + r.stderr }
  }

  const base = run()
  if (base.status !== 0) {
    console.error('自测没法开始：现有代码在闸门下就不通过（或闸门自己崩了）。先让它通过。\n' + base.out.trim())
    exitCode = 1
  } else {
    const probeTs = path.join(fe, 'src/zz-probe.ts')
    const probeVue = path.join(fe, 'src/zz-probe.vue')
    let total = 0
    const bad = []
    const changed = []
    for (const [label, kind, content, expect, line] of CASES) {
      rmSync(probeTs, { force: true })
      rmSync(probeVue, { force: true })
      writeFileSync(kind === 'ts' ? probeTs : probeVue, content)
      const r = run()
      const names = r.found.map((f) => f.replace(/@\d+$/, ''))
      if (expect === 'miss' || expect === 'fp') {
        if (expect === 'miss' ? names.length > 0 : names.length === 0) {
          changed.push(
            `    ${label}（记录的是「${expect === 'miss' ? '不报' : '报'}」，现在${names.length ? '报了' : '不报了'}）`
          )
        }
        continue
      }
      total++
      const want = expect ?? []
      const ok =
        names.length === want.length &&
        want.every((w) => names.includes(w)) &&
        (!line || r.found.every((f) => f.endsWith('@' + line)))
      if (!ok) bad.push(`    ${label}  期望 [${want.join(' + ')}]  实际 [${names.join(' + ')}]`)
    }
    const known = CASES.length - total
    if (changed.length) {
      console.log('提醒：已知面的行为变了，记得同步 check-types.mjs 头部的清单：\n' + changed.join('\n'))
    }
    if (bad.length) {
      console.error(`类型闸门变异自测：${total} 条断言里 ${bad.length} 条不符\n` + bad.join('\n'))
      exitCode = 1
    } else {
      console.log(
        `类型闸门变异自测通过（${total} 条断言；${known} 条已知面${changed.length ? '有变化' : '与记录一致'}）`
      )
    }
  }
} finally {
  rmSync(work, { recursive: true, force: true })
}
process.exit(exitCode)
