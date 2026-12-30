# 焦点区域与选择模型证据

本目录记录 2026-12-30 对 Lazy Coding 四区焦点循环和选择状态收敛的验收结果。验收使用隔离的 Rust 服务、真实 PTY、真实 Chromium/CDP 和真实 xterm 5.5 页面，不连接正在运行的用户实例。

## 结果摘要

- 焦点正序：`更改 → 终端 → 终端列表 → 项目 → 更改`
- 焦点反序：`项目 → 终端列表 → 终端 → 更改 → 项目`
- 项目切换在终端、终端列表、项目标签、更改区四种起始区域下保持原焦点区域
- 每个项目保留各自的当前终端，切项目不串终端
- 空终端列表仍经过终端空状态与空列表锚点，四区顺序不变
- 单项目/单终端仍完整经过四个焦点区域
- `F6` 重复按键每次前进一个区域；`Alt+N` 等非重复动作忽略 auto-repeat
- IME composition 不触发快捷键，提交文本只进入 PTY 一次
- `Ctrl+↑/↓` 命中时 PTY 输入为零；未绑定裸 `↑/↓` 与普通字符仍进入 PTY
- 设置弹窗获得并限制焦点，关闭后回到设置按钮
- 终端右键菜单获得焦点，`Escape` 后恢复原焦点区域
- 差异视图与焦点区域独立；项目切换关闭失效差异并回到终端视图；Monaco 输入框内快捷键被输入目标保护
- 快捷键设置、持久化配置、动作标题和 `aria-keyshortcuts` 使用同一配置投影

## 最终复跑

- `npm --prefix frontend test`：149/149 通过
- `npm --prefix frontend run build`：通过
- `MYSERVER_E2E_SKIP_BUILD=1 npm --prefix frontend run test:e2e`：通过
- 真实 PTY 字节探针：9/9 检查通过

## 原始结果

- `e2e-result.json`：`frontend/tests/e2e/sessionLifecycle.e2e.mjs` 完整真实 Chromium E2E 结果，重点查看 `checks.keyboardShortcuts`、`checks.diffFocus` 和 `checks.terminalConnectionToasts`
- `pty-focus-probe.json`：真实 shell `od`/Python PTY 字节记录，包含：
  - 裸 ↑：`BYTES-NORM:1b5b41`
  - Ctrl+↑ 被拦截：等待期 PTY 输入为 0，随后裸 ↓ 为 `BYTES-INTER:1b5b42`
  - 普通字符 `x`：`BYTES-TEXT:78`
  - IME 提交“文”：`BYTES-IME:e69687`

## 复跑命令

```sh
npm --prefix frontend test
npm --prefix frontend run build
MYSERVER_E2E_SKIP_BUILD=1 \
MYSERVER_E2E_OUTPUT=docs/evidence/focus-navigation/e2e-result.json \
npm --prefix frontend run test:e2e
```

完整 E2E 会自动创建临时 Git 差异夹具，并在 `finally` 中清理服务、浏览器、配置目录和夹具目录。
