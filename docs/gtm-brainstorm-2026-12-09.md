# xfade 上市头脑风暴纪要（2026-12-09）

参与专家：产品战略、技术架构、增长与市场（GTM）、开发者体验（DX）、红队/反方。
目标：尽快把 xfade 推向市场。

## 0. 现状基线

| 指标 | 数值 |
| :--- | :--- |
| 版本 | v0.18.3（2026-12-03） |
| 代码量 | ~6 万行 Rust，287 个提交，2026-07 立项 |
| 测试 | Linux + `XFADE_SECRETS=file` 下 `cargo test --workspace --exclude xfade-gui` 754 项全过（未覆盖系统钥匙串 / GUI） |
| 公开时间 | 2026-11-26（约 2 周） |
| GitHub | 1 star / 0 fork / 0 issue |
| 下载 | 每个版本 15–20 次 |
| 发版节奏 | 2026-12-02 单日 4 个版本（v0.17.0 → v0.18.2） |
| 主要竞品 | cc-switch ~16 万 star；claude-code-router ~3.9 万 star；LiteLLM / OpenRouter / Portkey |

一句话诊断：**功能远超用户规模，市场已有强势赢家；必须收窄定位、冻结功能、修掉核心 bug，然后用真实用户验证需求。**

## 1. 共识（5 位专家一致或多数同意）

1. **立即功能冻结。** 路由 v2、Smart Fader、Tier 矩阵、动态定价、审计导出不再新增功能，只修 bug。
2. **收窄到一个楔子场景：macOS + Claude Code + 用户自有的国产/第三方模型 key。** "能接国产模型"本身不是卖点（GLM、DeepSeek 已官方支持直连 Claude Code），卖点是下面三条：
   - 真 key 默认不进客户端配置（`xf-tok-*` 虚拟 token）；
   - 首个有效流事件前自动换路（429 / 超时 / 200 错误体）；
   - 输出开始后绝不重放（不重复计费、不重复执行工具）。
3. **不要等 1.0，先发公开试用版**，用真实用户数据决定 1.0 范围。
4. **零遥测前提下的反馈通道**：本地生成脱敏诊断报告（版本、错误码、路由轨迹，排除 key 和 prompt），用户预览后自行贴到 Issue。
5. **README 去营销化、去攻击性**：对比表不点名贬低竞品，所有数字可复现或标注前提。
6. **发版节奏改为周更 minor**，热修走 patch，避免"不稳定"的观感。

## 2. 分歧与裁决

| 议题 | 观点 | 裁决 |
| :--- | :--- | :--- |
| 首发看 star 还是看激活 | GTM：4 周 0→1000 star；产品/红队：star 不算数，看跑通与留存 | **以激活和一周留存为闸门**，star 作为传播结果指标，不作为决策依据 |
| 先中文还是先英文 | GTM：先中文 2 周再 Show HN；产品：中文 Claude Code 社区招种子用户 | **先中文**，种子验证通过后再上 Show HN |
| 支持多少工具 | 红队：只保 Claude Code + Codex；产品：1.0 只承诺 Claude Code | **首页只讲 Claude Code**；其他适配器保留但标注为 beta，不做新适配 |
| 是否继续投入 | 红队：一周验证不过就停或并入他人项目 | 接受红队的**止损线**（见 §5） |

## 3. 发布前必须修复（P0）

技术架构专家给出、主持人已在代码中复核的问题：

1. **流式转换跨数据块丢字（已复现）**
   `crates/core/src/proxy/convert.rs` 中 Chat→Messages（约 660 行）与 Chat→Responses（约 1229 行）对每个网络 chunk 独立执行 `String::from_utf8_lossy` + `parse_openai_sse_frames`，没有跨 chunk 缓冲。一个 SSE 事件被 TCP 拆成两块时会被丢弃，被拆开的多字节字符（中文）会被替换为乱码，而流仍报告正常结束。
   修复：引入跨 chunk 的字节缓冲，按 `\n\n` 组帧后再做 UTF-8 解码；补充"任意位置拆帧"的属性测试。
2. **路由提交非原子**：`crates/core/src/router/plan.rs`（约 923–1001 行）分别写快照、tier、override，中途失败会留下半套路由。改为单事务；用 v0.15 数据库验证升级、重复启动和 undo。
3. **新旧路由双写入口**：`store/db/mappings.rs` 仍只写旧表，`router/execution.rs` 优先 v2，用户的修改可能只在回退时才生效。统一写入口。
4. **Windows 凭据文件权限**：`crates/core/src/fsutil.rs` 忽略权限设置失败，应失败即停；实测 Windows 凭据库和 Linux 无 Secret Service 时的报错。
5. **macOS GUI 未公证**：公证前 GUI 仅标注"预览"，不阻塞 CLI 发布。

可以发布后再还的技术债：拆分 `proxy/convert.rs`（3184 行）、`service.rs`、`router/plan.rs`；移除路由 v1。

## 4. 门面与开发者体验（P1，首发前完成）

- **统一黄金路径**：`README.md`、`README.zh-CN.md` 与 `docs/getting-started.md` 的 Kimi / DeepSeek 命令不一致（`--tool claude` 和 `claude-code` 混用、`/v1` 和 `/anthropic` 两种 base URL、`--protocol` 时有时无）。统一成一条 `add` + `use` + `doctor` 路径。
- **新增 `xfade quickstart` 首次运行向导**（目标 < 2 分钟）：检测已安装工具 → 选内置 preset（Kimi / DeepSeek / GLM）→ 隐藏式输入 key → `use` + 安装守护进程 → `doctor` 摘要 → 提示重启 Claude Code，并给出一条命令恢复原配置。
- **收窄命令面**：顶层 27+ 个子命令按 Switch / Gateway / Advanced 分三组；`routing-v2`、`model-map template/profile`、`egress`、`handover` 等放进 Advanced。
- **README 修正**：
  - License 徽章指向不存在的 `LICENSE` 文件，应改为 `LICENSE-MIT` / `LICENSE-APACHE`；
  - 把已有的 `docs/demo.gif` 嵌入首屏（安装 → 切换 → `doctor` 显示 `GUARDED`）；
  - 删除 `(F5)`–`(F10)` 内部编号；
  - `~0.32 ms` 注明"本机 mock、无 TLS、无协议转换"，并附复现命令；
  - 离线价目表的代际与代码中硬编码的模型名不一致，标注"未核验"或修正；
  - 对比表删除对"其他切换器"的笼统指控。
- 错误信息给出下一步（如守护进程未就绪时提示 `xfade serve status`）；`doctor --security` 默认即为 true，这个参数应重新设计。
- 防重名：对外统一写 `xfade CLI` / `xfade.dev`，避免被 FFmpeg 的 `xfade` 滤镜淹没。

## 5. 市场验证实验（第 1 周，决策闸门）

招募 15–20 名目标用户（每天用 Claude Code、自有 ≥2 家模型 key、可从 cc-switch / CCR 用户中招募），任务：

1. 一条命令切到自己的 DeepSeek / Kimi；
2. 正常写代码 30 分钟；
3. 切回原配置，且不手改任何 JSON。

| 结果 | 决策 |
| :--- | :--- |
| ≥ 8 人完成，且一周后 ≥ 5 人仍在用，≥ 3 人报告故障转移救回了任务 | 继续，进入 §6 推广 |
| 3–7 人完成 | 访谈流失原因，修复后复测一轮 |
| < 3 人完成 | 止损：停止新功能，考虑把"零裸 key + 首字节前换路"能力贡献或并入现有项目 |

## 6. 推广节奏（验证通过后，4 周）

| 周 | 渠道 | 内容 | 指标 |
| :--- | :--- | :--- | :--- |
| W1 | LINUX DO、V2EX 分享创造 | "零裸 key + 首字节前换路"的 Claude Code 网关；30 秒演示 | 20 条真实 Issue / 反馈 |
| W2 | 掘金、公众号、少数派、B 站、小红书、即刻 | 密钥隔离与 failover 架构长文；429 / 超时 / 断流对照实测视频 | 一周留存 ≥ 40% |
| W3 | Show HN（美东周二/三上午）、r/ClaudeAI、r/LocalLLaMA、r/rust、X | 技术拆解 + 可复现实测 | HN 首页 |
| W4 | Product Hunt、awesome-claude-code、Dev.to | 接入教程，承接搜索长尾 | 持续周活 |

Show HN 标题草案：`Show HN: xfade – a local gateway for Claude Code that fails over before the first token and keeps real API keys out of configs`

定位语：

- 中文：Claude Code 的本地网关：出字前遇限流或超时自动换路，真 key 不进客户端配置。
- English: A local gateway for Claude Code that fails over before output starts and keeps real API keys out of client configs.

## 7. 合规与信任边界

- 只转发用户自有 API key；**拒绝代持订阅 / OAuth 凭证、多账号轮换、伪装客户端**（Anthropic 与 OpenAI 条款的明确禁区）。
- 转换后的实际上游模型名必须对用户可见（`xfade status` / 日志）。
- `xfade use` 在改写工具配置前先展示 diff，并保证一条命令恢复原配置。
- 主推签名校验（Sigstore）和 Homebrew 安装，弱化 `curl | sh`。

## 8. 商业化（暂缓）

本地核心永久免费开源，不抽模型流量佣金、不做托管中转。至少 3 个团队持续使用并愿意付费试点后，再考虑团队版：共享路由策略、预算上限、集中审计。

## 9. 行动清单

| 优先级 | 事项 | 负责方向 |
| :--- | :--- | :--- |
| P0 | 宣布功能冻结；发版改为周更 | 全员 |
| P0 | 修复 SSE 跨 chunk 组帧 + 拆帧属性测试 | 技术 |
| P0 | 路由提交原子化；统一新旧路由写入口；v0.15 → v0.18 升级回归 | 技术 |
| P1 | 统一中英 README / getting-started 黄金路径；修徽章、嵌入 demo、去内部编号、标注 benchmark 前提 | DX / GTM |
| P1 | `xfade quickstart` 向导 + 一键恢复 | DX |
| P1 | `xfade doctor --report` 脱敏诊断报告 | 技术 / DX |
| P1 | 兼容性回放矩阵：Claude Code × Anthropic / LiteLLM / Kimi / DeepSeek，覆盖工具调用、拆帧、首事件前切换、之后不重放 | 技术 |
| P1 | 招募 15–20 名种子用户，执行 §5 验证实验 | 产品 / GTM |
| P2 | 验证通过后执行 §6 推广节奏 | GTM |
| P2 | macOS GUI 公证；Windows 凭据实测 | 技术 |
| 后置 | 拆分超大模块、移除路由 v1、团队版探索 | 技术 / 产品 |
