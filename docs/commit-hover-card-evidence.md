# Commit Hover Card 实施与实验证据

## 结论

已把提交图每个 commit 行的原生 `title` 替换为 Teleport 到 `body` 的自定义 Hover Card，保留点击展开、文件列表和 diff 行为。最终采用 **timeline 单命令批量携带统计**，因为真实测量中它在请求数、首次 hover 完整展示延迟和滚动期 diff 工作量上都优于按需接口方案。

## 产品选择（需要用户最终确认）

1. **顶部身份与时间**：当前默认显示 **author / author date**，卡片顶部可见标签为“作者”，时间由 `Intl.DateTimeFormat` 按浏览器本地时区格式化。后端同时返回 `committer` 与 `committerDate`，切换到 committer 只需改 `COMMIT_CARD_IDENTITY`。
2. **底部摘要**：只显示 Git 的唯一短 hash（`%h`），不展开完整 OID；短 hash 仍可点击复制完整 OID。提交关联的分支、远程分支与 tag 胶囊显示在摘要下方，也就是原完整 OID 行的位置。

这两项属于产品偏好，无法由性能实验裁决；当前实现同时把可切换点集中在 `frontend/src/commitHoverCard.ts`。

## 统计口径

- 单次后端命令：`git log ... --numstat -z -M --diff-merges=first-parent --root --no-ext-diff`。
- 合并提交固定以第一父提交为基线；root commit 使用 `--root` 与空树比较；空提交/空 diff 得到 `0 files · +0 -0`。
- 重命名使用 `-M`，每个重命名记录只计一个文件；二进制文件计入文件数，插入/删除为 0，并在无障碍文本中明确二进制数量。
- 文件数、插入数、删除数来自同一次 `--numstat` 解析，且测试以真实 `git diff --shortstat` / `git diff --numstat` 输出为 oracle。
- 当前仓库是 SHA-256 仓库（完整 OID 64 位），短 hash 由 Git `%h` 给出；已验证 SHA-1 与 SHA-256 两种 OID 长度。

## 架构比较

对比实验使用 91 个提交的 fixture（首页 50 行，包含 root、merge、空 merge、rename、binary、empty 和长 commit message）及一个 50×4001 行文本变更的 heavy fixture。原始数据见 `docs/evidence/commit-hover-card/comparison.json`。

| 指标 | timeline 批量（最终采用） | hover 按需 + 512 LRU 缓存（原型） |
| --- | ---: | ---: |
| 首页 timeline 请求 | 1 | 1 |
| 6 个不同 commit hover 的额外 stats 请求 | 0 | 6 |
| 重复 hover 后的 stats 请求 | 0 | 0（缓存命中） |
| 卡片 ready（含 100ms hover intent） | 102.1–108.6 ms | 102.0–116.6 ms |
| 首次 hover 统计完整可见 | 与 ready 同时（0ms 额外等待） | 124.1–126.0 ms |
| 滚动期间 stats/diff 请求 | 0 | 0 |
| 滚动帧 p95 / 丢帧 | 16.7 ms / 0 | 16.8 ms / 0 |
| 50 提交批量 Git 逻辑耗时（fixture） | 3.7 ms（整页 HTTP 中位数 34.69 ms） | 逐提交调用中位数 21.89 ms；50 次共 1095.58 ms（朴素对比） |
| heavy fixture 额外初始 Git 耗时 | 33.18 ms（baseline 2.43 ms） | 单次 hover diff 2.4 ms |

**推荐：timeline 批量。** 它把 hover 请求降为 0，首次 hover 的完整统计早约 16–22ms 出现，滚动期不产生任何 diff 请求，且仍然只需一次 Git 进程（`git log --numstat`）。唯一风险是极端大 diff 仓库会给首页增加批量统计成本；heavy fixture 的初始成本约 +31ms。若未来目标仓库出现更大的 50 提交 diff，应重新测一次再考虑切换。

## 原型实验结果

- 打开延迟：0ms 在 8 行快速扫过时误触发；60/100/140/200ms 均无误触发。选择 **100ms**。
- 关闭延迟：0ms 无法跨间隙稳定停留；100/140/200ms 可稳定跨 8px 间隙。选择 **120ms**。
- 定位：桌面布局优先 **锚定行右侧**，空间不足翻转左侧，垂直夹紧平移；左右都放不下时回退到下方/上方翻转并水平夹紧。长正文限制卡片最大高度并允许正文内部滚动。
- 圆角：`--radius-control` 8px、`--radius-component` 10px、`--radius-panel` 16px；对 360px 浮动卡片选择 **`--radius-panel`**。
- 支持浏览器计算样式：`border-radius: 16px; corner-shape: superellipse(2); clip-path: none`（Chrome 155）。
- 不支持 `corner-shape` 的 Chromium 138：`border-radius: 16px` + 现有 `clip-path: shape(...)` fallback，见 `fallback-styles.json` 与 `fallback-shape.png`。

原始延迟/圆角原型数据见 `docs/evidence/commit-hover-card/prototype-results.json`。

## 交互与可访问性

- hover 100ms 意图延迟；卡片可移入阅读/滚动，离开 120ms 后关闭；移出提交图不会形成不可退出的鼠标陷阱。
- 键盘 focus-visible 立即展示；`role="tooltip"`，活动行通过 `aria-describedby` 关联；Escape 关闭且焦点仍在原行；卡片没有 tabindex，不抢焦点。
- 触摸端 `pointerType !== "mouse"` 不打开 hover card，点击仍展开文件列表；见 `touch-degradation.json`。
- 长 subject/body 使用纯文本插值（无 `v-html`），`overflow-wrap:anywhere` / `white-space:pre-wrap`，不含空格的文本也不会撑破布局；`window.__commitXss` 验证未执行。
- 窄面板 220px、720×480 窗口、150% 缩放和平移坐标转换均保持卡片完整可见；见 `boundary-geometry.json` 与单元测试。
- 已展开提交行上 hover 不覆盖文件行；点击提交会先收起卡片，文件点击、diff 面板和提交差异行为不变；见 `click-diff-integrity.json`。
- 黄色短 hash 仅响应鼠标点击并复制完整 OID；不进入 Tab 顺序。成功后显示 `已复制完整 OID`，失败显示 `复制失败`，通过 `role="status"` / `aria-live="polite"` 播报，1.6 秒后消失，卡片保持打开；见 `copy-interaction.json` 与 `copy-feedback.png`。完整 OID 不再直接展示，原位置改由与历史行共用的引用胶囊组件呈现。

## 验收证据索引

- Rust 测试：`src/git.rs` 与 `src/main.rs` 测试覆盖 root/rename/binary/empty/first-parent merge 的 oracle 对比。
- 前端测试：`frontend/tests/commitHoverCard.test.mjs`（日期本地化、默认短 hash、定位/翻转/缩放、纯文本安全、引用胶囊组件契约）与 `frontend/tests/commitRefs.test.mjs`（胶囊颜色、顺序和图标）。
- 构建/测试结果：`docs/evidence/commit-hover-card/verification.json`。
- 计算样式：`computed-styles.json`、`fallback-styles.json`。
- 截图：`desktop-card.png`、`long-body.png`、`keyboard-focus.png`、`narrow-panel.png`、`zoom-150.png`、`fallback-shape.png`、`expanded-row-hover.png`。
- 几何：`boundary-geometry.json`、`scroll-performance.json`。
- 可访问树：`accessibility.json`。
- 鼠标交互：`mouse-interaction.json`（移入卡片保持打开，移出关闭）。
- Hash 复制：`copy-interaction.json`、`copy-feedback.png`（完整 OID 值、复制反馈、失败路径、无焦点抢占）。
- 网络记录：`network.json`。
- 真实 Git oracle：`oracle-verification.json`（91 个提交全部匹配 `--shortstat` 与 `--numstat`）。
- 点击/diff 回归：`click-diff-integrity.json`。
- 架构比较：`comparison.json`。
