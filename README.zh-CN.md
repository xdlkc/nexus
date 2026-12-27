# Nexus

[English](./README.md) | 简体中文

**事件驱动、双核路由的自主 Super-Agent 系统底座（Control Plane & Multi-Harness Runtime）。**

Nexus 将即时通讯（飞书、钉钉、Telegram、Slack、微信）、代码托管平台（GitHub 多仓库 Issues / PRs / Reviews / CI）与办公套件（Google Workspace）接入统一的事件流，在后台通过**独立隔离的 Agent 身份与工作空间**并发调度多种 Coding Harness（`codex`、`claude-code`、`pi-native`、`pi-rpc`、`opencode`、`agy`）完成研发与日常任务，让人的角色从繁琐的“单会话盯梢与上下文搬运”上移到更高层的 **“决策与验收”**。

---

## 打开工作台，先看交接简报

从仓库根目录启动服务，打开[工作台](http://127.0.0.1:3082/#workspace)。默认的 **交接简报** 优先列出待答问题、受阻任务和待验收项。点「直接回答」，编辑后点「确认答复并继续」即可续办这一张工单。「只标已读」只更新当前浏览器的阅读记录。

**发第一单**时点简报右上角的 **新建任务**，在弹窗里选择仓库、填写任务，按 Enter 或点「发送」。也可以进入 **全部话题** 或仓库频道，用底部输入框发送。手机点底部「频道」进入全部话题，点左上角「打开频道」选择仓库。到「正在执行」看进度，到「待办与审批」处理决策、验收和发布审批。

**快捷工具**在空白简报的「暂无待处理事项」下方，再往下是已展开的 **团队派发演练**。有工单时，工具区移到交接队列右侧，窗口变窄时在队列下方，演练也在工具区里。手机点底部 **工具** 即可选择。

- **拆开跟进** 可把一句话拆成 2 到 8 件事。已写好新任务时，点 **拆成多件**。无需仓库或模型即可保存、改期和记录进展。保存后从 **打开托付** 或频道菜单的「多件托付」找回。配置仓库后可预览并确认派发选中的事项，每件单独建单。[多件托付](docs/010-work-plans.md)
- **看图提改** 提供示例图。点「用我的截图」换图，标记位置并填写意见，再点「预览清单」复制文字或下载批注图。要交回真实工单，先选择交付再确认。原图留在浏览器，工单只收到页面名、尺寸、坐标和修改意见。新汇报下方可展开「对照上次批注」。[截图批注](docs/009-visual-review.md)
- **试写复测稿** 可用两份示例练习。已有仓库时先在「适用仓库」选「示例演练 · 不保存」，再点「模拟下次合并」。为仓库保存格式后入口变为 **复测草稿**。可开启合并后自动备稿，逐份核对、改写和复制。草稿不会自动发送。[复测指南](docs/008-retest-drafts.md)
- **只问一下** 可在工具区试用。要问某张工单，选中问题或汇报的原文，再点卡片上的「只问一下」，手机上也可用「换一句」。原需求和上次决定可在本机查阅。「问模型」会把有限的原文、问题和上一轮模型问答交给路由模型。关闭面板会清空旁问。「带回这一句」先打开草稿，确认后才续办工单，后续结果可能回到原渠道。[旁问范围](docs/007-briefing.md#只问一下)
- **团队派发演练** 无需仓库或模型。模拟合并或关闭 A、B 的 PR，观察验收条件。配置仓库后可点「带到仓库编辑」，核对执行预设并预览，最后确认才会真实派发。[简报与演练](docs/007-briefing.md)

## 核心思想

- **最小化注意力消耗**：Nexus 仅在结果就绪（`Ready`）、需要关键决策（`Blocked` / `Waiting`）或任务异常时主动发声，其余时间在后台静默推进。
- **跨信道全局连续与会话隔离**：无论在飞书话题、钉钉群聊、GitHub Issue/PR 还是 Web 工作台协同，系统都维护统一的长期记忆（`.nexus/MEMORY.md`）；同时，Worker 历史注入层（`src/workers/history.rs`）严格按 `(source, kind, conversation path)` 隔离不同会话线程的历史上下文，避免跨话题串扰。
- **宿主机与 Agent 身份完全隔离**：Nexus 拥有独立凭证沙箱（`.nexus/agent-home/`）与 CLI 垫片层（`.nexus/worker-bin/`），配合 `.nexus/worker-gitconfig` 将 Git 提交身份与 `gh` / `lark-cli` / `gws` / `dws` 账号彻底解耦，并从子进程环境清洗敏感凭证（`*_SECRET*`、`*_TOKEN*`、`*_KEY*`、`*_PASSWORD*`）。若独立 Agent 账号对目标仓库仅有只读权限，可通过 `AgentIdentityConfig.use_host_gh` 显式复用宿主机 `gh` 登录态。
- **严格的 Worker 工作区边界**：Worker 提示词严格限制所有文件读写、检索与 Shell 命令仅在分配的 `git worktree` 与 `.nexus/MEMORY.md` 内执行，禁止扫描宿主机个人目录（`~`、`$HOME`、`~/Documents`、`~/Library` 等），防止触发 macOS TCC / iCloud 隐私弹窗；遇到未定义工具或需求歧义时通过 `nexus worker report --status waiting` 询问用户。
- **确定性守门 + 判别式分诊 + 生成式编排**：用确定性规则（`Gate`）与轻量判别模型（Tier-1 `Jev`）过滤噪音和提示词注入，只把跨任务协调交给生成式总控（Tier-2 `Router`）。
- **工单与执行器解耦**：工作单元（`Ticket`）持有独立的工作区与输入历史，支持在运行中途热切换 **`Harness × Provider × Model × ThinkEffort`**。

---

## 系统架构

```mermaid
flowchart TD
  subgraph Peripherals["周边工作环境 - Sources and Channels"]
    IM["即时通讯: 飞书 / 钉钉 / Slack / Telegram / 微信"]
    GH["代码协作: GitHub Issues / PRs / Reviews / CI"]
    GWS["办公套件: Google Workspace Gmail / Calendar / Drive"]
    WEB["交接简报与协作频道 #workspace"]
  end

  subgraph Intake["三级事件过滤与准入 - Event Intake"]
    Gate["Tier-0 确定性准入: 白名单 / 唤醒词 / 幂等去重"]
    FanOut["Thread 订阅直通: 已绑定话题直接投递对应工单"]
    Triage["Tier-1 判别式分诊 Jev: 防注入检测 / 主动规则匹配 / 复杂度定级"]
  end

  subgraph Brain["常驻总控层 - Router Control Plane"]
    Router["Tier-2 全局 Router: 自动批处理 / 链式上下文召回 / 多信道统一回复"]
    Memory["持久化长期记忆: .nexus/MEMORY.md 自动沉淀里程碑与架构决策"]
  end

  subgraph Hands["多态执行与身份隔离层 - Polymorphic Worker Pool"]
    Dispatcher["工单调度器: 动态匹配与中途热切换 Harness x Provider x Model x ThinkEffort"]
    Shims["独立身份沙箱: .nexus/agent-home 与 .nexus/worker-bin 隔离垫片"]
    Workers["Git Worktree 并发池: codex / claude-code / pi-native / pi-rpc / opencode / agy"]
    Traces["内部执行轨迹: .nexus/traces/*.jsonl 实时记录思考链与工具调用"]
  end

  subgraph Foundation["持久化与自愈回路 - Persistence and Watchdog"]
    Store[("SQLite WAL 状态库: .nexus/nexus.db")]
    Watchdog["外部 Watchdog: 存活监控 / 语义死循环检测 / 自动升档恢复"]
  end

  Peripherals -->|"环境事件"| Gate
  Gate -->|"已订阅话题"| FanOut
  Gate -->|"候选新事件"| Triage
  Triage -->|"高置信度直派"| Dispatcher
  Triage -->|"复杂协调或模糊请求"| Router
  Router -->|"分派或续跑工单"| Dispatcher
  Router <-->|"读取与沉淀"| Memory
  FanOut -->|"上下文直通"| Dispatcher
  Dispatcher --> Shims
  Shims --> Workers
  Workers -->|"实时写入步骤"| Traces
  Workers -->|"结构化汇报或提问"| Router
  Router -->|"按信道习惯输出"| Peripherals
  Router <--> Store
  Dispatcher <--> Store
  Watchdog -.->|"巡检与自愈"| Dispatcher
```

### 关键机制

1. **三级事件过滤与双核路由（Dual-Engine Router）**
   - **Tier-0（确定性快路径 `Gate`）**：毫秒级校验白名单、唤醒词、Bot 自回声过滤、`(sourceId, externalId)` 幂等去重与行内指令（`[harness:provider/model:think]`）；对已绑定工单的话题通过 **Subscription Fan-out** 直通对应 Worker。
   - **Tier-1（判别式分诊器 `Jev`）**：支持本地启发式 `HeuristicJevClassifier` 与远端 `HttpJevClient`，执行提示词注入防火墙（`injection_risk >= 0.80` 拦截）、主动规则并发评估、路由动作判定与 `(task_kind, complexity)` 定级。
   - **飞书免唤醒词**：私聊和已绑定工单的话题回复无需 @ 机器人。在 `auto` 模式下，`allowed_actors` 白名单里的用户在 `feishu.chat_ids` 配置的群聊中说“帮我给登录模块补一个回归测试”，远端 Jev 可以识别这种明确请求并新建工单。普通闲聊、只 @ 其他人的消息不会走这条路径。机器人须能收到未 @ 的群消息；本地回退不会推断这类任务请求。
   - **Tier-2（生成式 `Router`）**：负责跨任务协调、**Inline & Spill + 链式召回**（`trigger/<id>`、`thread/<key>`、`ticket/<id>`、`ticket/<id>/report/<assignmentId>`、`decision/<id>`）以及事件密集时的 **Auto-Batching**（支持 `off | observe | auto` 接单模式）。详见 [docs/001-domain.md](docs/001-domain.md) 与 [docs/002-router-and-jev.md](docs/002-router-and-jev.md)。

2. **多态 Worker 引擎、优先级槽位与级联模型目录**
   - 每个工单在独立的 Git Worktree（`.nexus/worktrees/<short_name>`，分支 `agent/<short_name>`）中运行，通过 `HandoffCard` 在热切换 Harness 时无缝交接上下文与工作区 Diff。
   - **GitHub Issue 交付**：Worker 未交付就停下时，奈克斯会用原分支和工作区自动接续一次。代码改动须确认当前提交已进入开放或已合并的 PR，才标记为待审；需要人工回答具体问题时不自动接续。守护进程本身在执行中重启时，须由人工跟进恢复。Shuttle 的状态回执不会唤醒工单。
   - **GitHub 分诊恢复**：在 `auto` 模式下，监听仓库的 Issue 已入队却缺少评估任务时，奈克斯会自动恢复评估。评估失败会保留错误并退避重试。接单会回复确认；没有行内目标时优先用已配置的报障执行器。
   - **仓库 SOP**：`nexus sop plan` 按请求目标匹配奈克斯统一维护的流程。`nexus sop run` 支持包含起止节点的 `--from` / `--to` 区间，核验已有前置条件，不满足时暂停。打标签和正式发布需要分别显式授权。详见 [docs/006-sop.md](docs/006-sop.md)。
   - `WorkerSlots`（默认 `max_concurrent_workers = 4`）在 `N >= 2` 时为人类唤醒消息保留专用槽位，避免人工跟进被后台任务饿死。
   - 统一 `WorkerHarnessDriver` 覆盖 `codex`、`claude-code`、`pi-native`（内置 ReAct 循环，首次文件编辑后自动从 `Planning` 降档至 `Implementation` 推理强度）、`pi-rpc`、`opencode` 与 `agy`（基于官方无头模式 `stream-json` 与 `--mode auto` 调用未修改的 Google Antigravity CLI，绝不提取凭据或作为裸模型代理）。
   - `GET /api/worker/models` 自动聚合 `pi --list-models`、`~/.pi/agent/{models.json,settings.json,models-store.json}`、`~/.codex/{config.toml,models_cache.json}`、`~/.claude/settings.json`、`~/.config/opencode/opencode.json` 与 `agy models`（60 秒缓存）。详见 [docs/003-worker-harnesses.md](docs/003-worker-harnesses.md)。

3. **独立身份沙箱、垫片层与富媒体投递**
   - `<state_dir>/worker-bin/` 自动生成 `gh-agent`（及 `gh`）、`lark-bot`（及 `lark-cli`）、`gws-agent`（及 `gws`）、`dws-agent`（及 `dws`）与 `nexus-worker` 垫片，配合 `<state_dir>/worker-gitconfig`（`GIT_CONFIG_GLOBAL`）完成身份隔离。
   - 飞书（`lark-bot`）与钉钉（`dws-agent`）支持 Markdown 富文本与本地/网络图片投递。详见 [docs/004-persistence-and-shims.md](docs/004-persistence-and-shims.md) 与 [docs/005-adapters-matrix.md](docs/005-adapters-matrix.md)。

4. **双模式 Web 控制台（`127.0.0.1:3082`）**
   - 基于 **React 19 + TypeScript + Vite + Tailwind CSS v4**（`web/`）构建：
     - **工作台**（`#workspace`）从交接简报进入。左栏按工作台、协作频道和消息来源分组。任务输入框可选引擎、模型和推理深度，经 `POST /api/triggers` 投递。话题详情包含讨论、执行步骤和变更。
     - **工单与轨迹**（`#admin`）打开工单管理，支持切换模型、查看执行轨迹（`.nexus/traces/*.jsonl`）、消息记录以及信号与路由。「设置与治理」可检查预算、身份、仓库和模型。后台还提供记忆与仓库经验、工具链与隔离。

---

## 快速开始

### 环境要求

- **编译与运行时**：Rust `1.85+`（Edition 2024）、Node.js `20+`（用于构建 `web/` 前端）、`git` `2.32+`
- **按需安装的外部 CLI**：`gh`、`lark-cli`、`dws`、`gws`、`codex`、`claude`、`pi`、`opencode`、`agy`

### 编译构建

```bash
git clone https://github.com/xdlkc/nexus.git
cd nexus

# 1. 构建 TypeScript 前端控制台（输出至 web/dist）
cd web && npm install && npm run build && cd ..

# 2. 编译 Rust 核心二进制
cargo build --release
```

### 初始化与启动

```bash
# 探测本机工具链、生成 .nexus/worker-bin 垫片并写入 .nexus/config.json
./target/release/nexus setup --state-dir .nexus

# 为 Nexus 登录独立的 GitHub 账号（与宿主机 ~/.config/gh 完全隔离）
GH_CONFIG_DIR="$PWD/.nexus/agent-home/gh" gh auth login -h github.com -p https -w

# 启动常驻守护服务与 Web 控制台（默认监听 http://127.0.0.1:3082）
./target/release/nexus start --state-dir .nexus
```

在「设置与治理」中，仓库可填写 `owner/repo` 或 `https://github.com/owner/repo` 这样的 GitHub 仓库网址。Nexus 会把网址保存为 `owner/repo`。默认仓库也支持 `repositories` 中已配置的本地仓库别名。请在「身份」中填写有效的 Git 提交邮箱。校验失败时，按高亮字段的提示修改后重新保存。

常用 CLI 子命令：

- `nexus start --state-dir .nexus --once`：执行单次确定性轮询与副作用排空循环后退出并输出 JSON 摘要。
- `nexus status --api-url http://127.0.0.1:3082`：查询运行中守护进程的实时状态。
- `nexus worker report|read|handback|switch-target`：供 Worker Harness 通过 `nexus-worker` 回调控制面。

---

## 开发与测试

```bash
# 运行全部单元、集成与端到端仿真测试
cargo test

# Dashboard 与 Web 测试（Node.js 24，已安装 web 依赖）
node --test tests/dashboard/*.cjs

# 前端类型检查与生产构建
(cd web && npm run build)

# 浏览器回归需要 Python Playwright 和 Chrome 或 Chromium
cargo build
python3 tests/browser/workbench.py -v
cargo build --release
NEXUS_E2E_BIN=target/release/nexus python3 tests/browser/performance.py -v
```

---

## 设计文档

- [001 — 领域模型与状态契约](docs/001-domain.md)
- [002 — 双核路由与上下文缓存](docs/002-router-and-jev.md)
- [003 — 多态 Worker 池与 Harness 驱动](docs/003-worker-harnesses.md)
- [004 — 持久化存储、凭证垫片与 Watchdog](docs/004-persistence-and-shims.md)
- [005 — 外设适配器矩阵](docs/005-adapters-matrix.md)
- [006 发布审批](docs/006-sop.md)
- [007 交接简报与团队派发演练](docs/007-briefing.md)
- [008 合并后，按样稿准备复测说明](docs/008-retest-drafts.md)
- [009 看图提改](docs/009-visual-review.md)
- [010 多件托付](docs/010-work-plans.md)

---

## 许可证

MIT（见 [Cargo.toml](Cargo.toml) 声明）
