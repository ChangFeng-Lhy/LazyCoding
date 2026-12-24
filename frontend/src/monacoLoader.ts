// 维护一次只生成一次的 Monaco worker 与常用语言注册。
// 与 DiffViewer 分离是为了让类型检查只引用 monaco-editor 的公共 API 声明。

import EditorWorker from '../node_modules/monaco-editor/esm/vs/editor/editor.worker.js?worker'
import '../node_modules/monaco-editor/esm/vs/base/browser/ui/codicons/codicon/codicon.css'
import * as monaco from '../node_modules/monaco-editor/esm/vs/editor/editor.api.js'

let configured = false

export async function loadMonaco() {
  if (!configured) {
    configured = true
    self.MonacoEnvironment = {
      getWorker() {
        return new EditorWorker()
      },
    }
    // 仅注册 basic-languages 的纯语法高亮定义（不含 JSON/TS 等会启动语言服务 worker 的
    // features）；未知语言回退为 plaintext。
    await Promise.all([
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/rust/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/typescript/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/javascript/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/css/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/html/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/markdown/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/python/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/go/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/java/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/cpp/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/csharp/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/shell/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/yaml/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/xml/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/sql/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/php/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/ruby/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/dockerfile/register.js'),
      import('../node_modules/monaco-editor/esm/vs/languages/definitions/ini/register.js'),
    ])
    // JSON 只用纯文本分词器，不启用会启动语言服务 worker 的 JSON 诊断/补全。
    monaco.languages.register({ id: 'json', extensions: ['.json', '.jsonc', '.json5'] })
    const tokenization: { createTokenizationSupport(comments: boolean): never } = await import(
      // @ts-ignore 该子路径没有类型声明，仅在本处使用其运行时函数
      '../node_modules/monaco-editor/esm/vs/languages/features/json/tokenization.js'
    )
    monaco.languages.setTokensProvider('json', tokenization.createTokenizationSupport(true))
  }
  return monaco
}

const EXTENSION_LANGUAGES: Record<string, string> = {
  rs: 'rust',
  ts: 'typescript',
  tsx: 'typescript',
  mts: 'typescript',
  cts: 'typescript',
  js: 'javascript',
  jsx: 'javascript',
  mjs: 'javascript',
  cjs: 'javascript',
  json: 'json',
  jsonc: 'json',
  json5: 'json',
  css: 'css',
  scss: 'css',
  less: 'css',
  html: 'html',
  htm: 'html',
  vue: 'html',
  svelte: 'html',
  md: 'markdown',
  markdown: 'markdown',
  mdx: 'markdown',
  py: 'python',
  pyi: 'python',
  go: 'go',
  java: 'java',
  kt: 'java',
  kts: 'java',
  scala: 'java',
  c: 'cpp',
  h: 'cpp',
  cc: 'cpp',
  cpp: 'cpp',
  cxx: 'cpp',
  hpp: 'cpp',
  hh: 'cpp',
  cs: 'csharp',
  sh: 'shell',
  bash: 'shell',
  zsh: 'shell',
  fish: 'shell',
  yml: 'yaml',
  yaml: 'yaml',
  xml: 'xml',
  svg: 'xml',
  toml: 'ini',
  ini: 'ini',
  cfg: 'ini',
  conf: 'ini',
  sql: 'sql',
  php: 'php',
  rb: 'ruby',
  dockerfile: 'dockerfile',
  txt: 'plaintext',
  log: 'plaintext',
}

const FILENAME_LANGUAGES: Record<string, string> = {
  dockerfile: 'dockerfile',
  makefile: 'shell',
  '.gitignore': 'plaintext',
  '.gitattributes': 'plaintext',
  '.editorconfig': 'ini',
  cargo: 'ini',
}

export function languageForPath(path: string): string {
  const name = path.split('/').pop()?.toLowerCase() ?? ''
  if (FILENAME_LANGUAGES[name]) return FILENAME_LANGUAGES[name]!
  if (name.startsWith('dockerfile')) return 'dockerfile'
  const dot = name.lastIndexOf('.')
  if (dot < 0) return 'plaintext'
  return EXTENSION_LANGUAGES[name.slice(dot + 1)] ?? 'plaintext'
}
