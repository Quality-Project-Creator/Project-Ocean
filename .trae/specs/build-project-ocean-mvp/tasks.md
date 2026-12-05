# Tasks

- [x] Task 1: 搭建 Rust workspace 骨架与核心领域模型
  - [x] SubTask 1.1: 创建 workspace `Cargo.toml`，members 为 `crates/ocean-core`、`crates/ocean-acp`、`crates/ocean-cli`、`crates/ocean-ui`；`default-members` 只含前三个，保证无头环境可构建
  - [x] SubTask 1.2: 在 `ocean-core` 定义领域类型（Project、AgentConfig、Task、TaskState、Role、Event）并支持 serde 序列化
  - [x] SubTask 1.3: 实现 `.ocean/` 上下文目录初始化与读写（`project.json`、`tasks.json`、`sessions/*.jsonl`、`AGENTS.md`）
  - [x] SubTask 1.4: 为领域类型与上下文读写补单元测试

- [x] Task 2: 实现文件写入并发锁（FileLockManager）
  - [x] SubTask 2.1: 路径规范化与重叠判定（同一文件、文件与目录的父子包含）
  - [x] SubTask 2.2: 写租约的授予、释放、等待队列与超时释放
  - [x] SubTask 2.3: 单元测试覆盖冲突串行化、无冲突并行、释放后唤醒

- [x] Task 3: 实现 ACP 智能体注册表（内置预设 + 用户配置）
  - [x] SubTask 3.1: 编写 `crates/ocean-core/assets/agents.toml`，内置 10 个以上 ACP 智能体预设（名称、启动命令、参数、说明），用 `include_str!` 内嵌
  - [x] SubTask 3.2: 加载用户级配置并与内置预设合并（同名覆盖），支持保存与必填字段校验
  - [x] SubTask 3.3: 单元测试覆盖合并、覆盖、非法配置报错

- [x] Task 4: 实现 ACP 客户端与 stdio 子进程传输
  - [x] SubTask 4.1: 基于 `agent-client-protocol`（+ tokio 工具库）实现子进程启动、initialize、`session/new`、`session/prompt`
  - [x] SubTask 4.2: 将会话更新（session update）转换为内部 `Event` 并流式推送
  - [x] SubTask 4.3: 集成测试覆盖连接、发送提示、接收输出、进程退出

- [x] Task 5: 实现 `ocean-mock-agent` 测试替身
  - [x] SubTask 5.1: 实现最小 ACP stdio 服务端（initialize、session/new、session/prompt）
  - [x] SubTask 5.2: 支持脚本化行为：写文件、第 N 次探测后上报完成、永不上报完成、超时、返回校验问题
  - [x] SubTask 5.3: 为每种脚本化行为补测试

- [x] Task 6: 实现编排器（主智能体，位于新 crate `crates/ocean-orchestrator`）
  - [x] SubTask 6.1: 目标拆解：通过 planner 会话产出结构化任务列表（标题、提示词、角色、写入路径、批次、依赖），解析失败时回退为单任务
  - [x] SubTask 6.2: 队列 + 批次 + 并发上限调度器
  - [x] SubTask 6.3: 角色提示词与项目上下文（`AGENTS.md`、相关 `INDEX.md`）注入
  - [x] SubTask 6.4: 子智能体会话生命周期：为每个任务新建 Project Ocean 自带身份的 ACP 会话，输出落盘到 `sessions/*.jsonl`
  - [x] SubTask 6.5: 完成确认循环（GOAL）：解析完成标记，持续发送状态确认消息直到上报完成、达到探测上限或超时
  - [x] SubTask 6.6: 写锁集成：按任务声明的写入路径申请租约，冲突时等待
  - [x] SubTask 6.7: 校验智能体审核：任务完成后由独立校验会话审核，通过则完成并释放锁，不通过则带问题回退重试，超过重试上限标记失败
  - [x] SubTask 6.8: 事件总线（broadcast）供 CLI 与 UI 订阅
  - [x] SubTask 6.9: 集成测试：多任务多批次、路径冲突串行化、完成确认轮询、校验失败回退

- [x] Task 7: 编写角色提示词模板
  - [x] SubTask 7.1: 编写 `orchestrator.md`、`coder.md`、`verifier.md`、`docs.md` 模板与占位符渲染
  - [x] SubTask 7.2: `coder.md` 融合改造后的 Superpowers 工作流（测试驱动、系统化调试、完成前验证，去掉人工确认环节）与 Ponytail 效率/审查规则，并要求产出 `AGENTS.md` 与模块 `INDEX.md`
  - [x] SubTask 7.3: 约定校验者输出结构（是否通过 + 问题列表）并实现解析
  - [x] SubTask 7.4: 单元测试覆盖渲染与解析

- [x] Task 8: 实现 `ocean-cli` 无头入口
  - [x] SubTask 8.1: 实现 `project create`、`project list`、`agents list`、`agents add`、`run`、`status` 子命令
  - [x] SubTask 8.2: `run` 支持 `--mock` 使用测试替身，并实时打印事件
  - [x] SubTask 8.3: 端到端冒烟测试（mock 智能体跑完一个多任务目标）

- [x] Task 9: 实现 `ocean-ui` GPUI 界面
  - [x] SubTask 9.1: GPUI 应用骨架，订阅编排器事件总线
  - [x] SubTask 9.2: 项目列表与创建项目
  - [x] SubTask 9.3: 智能体看板：角色、当前任务、状态、输出流、文件锁持有情况
  - [x] SubTask 9.4: 智能体配置面板：内置预设选择与手动填写命令/参数/环境变量并保存
  - [x] SubTask 9.5: `cargo check -p ocean-ui` 通过（需要系统库 xkbcommon、wayland、vulkan、udev、dbus）

- [x] Task 10: 文档与验收
  - [x] SubTask 10.1: 编写 README（架构、运行方式、系统依赖、ACP 智能体配置说明）
  - [x] SubTask 10.2: 编写根 `AGENTS.md` 与各 crate 的 `INDEX.md`
  - [x] SubTask 10.3: 运行全量测试并逐项核对 `checklist.md`

- [x] Task 11: 补齐验收缺口（并发上限、校验重试耗尽、提示词内容断言、名不副实的测试名）
  - [x] SubTask 11.1: 为编排器补并发上限测试（任务数大于 `concurrency` 时多余任务保持排队，槽位释放后才启动）
  - [x] SubTask 11.2: 为校验重试耗尽补测试（`max_attempts` 用尽后任务标记 `Failed` 并记录原因与校验问题）
  - [x] SubTask 11.3: 为 coder 提示词补内容断言（含 Superpowers 工作流与 Ponytail 规则、不含人工确认环节、要求产出 `AGENTS.md` 与模块 `INDEX.md`）
  - [x] SubTask 11.4: 修正名不副实的测试名（如 `registry::tests::every_builtin_is_launchable_and_well_formed` 只校验字段合法性），避免误导

# Task Dependencies
- Task 2、Task 3、Task 7 依赖 Task 1，三者之间可并行
- Task 4 依赖 Task 1
- Task 5 依赖 Task 4（复用同一套 ACP 协议类型），可与 Task 6 的调度部分并行推进
- Task 6 依赖 Task 1、2、3、4、5、7，在新 crate `crates/ocean-orchestrator` 中实现（同时依赖 `ocean-core` 与 `ocean-acp`，避免循环依赖），需加入 workspace members 与 default-members
- Task 8 依赖 Task 6
- Task 9 依赖 Task 1 与 Task 6 的事件总线（可与 Task 8 并行）
- Task 10 依赖 Task 8、Task 9
