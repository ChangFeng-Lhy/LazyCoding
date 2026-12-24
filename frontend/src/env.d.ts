/// <reference types="vite/client" />

declare module '../node_modules/monaco-editor/esm/vs/languages/definitions/*/register.js'
declare module '../node_modules/monaco-editor/esm/vs/languages/features/json/tokenization.js' {
  export function createTokenizationSupport(supportComments: boolean): unknown
}
declare module '../node_modules/monaco-editor/esm/vs/editor/editor.api.js' {
  export * from 'monaco-editor'
}
