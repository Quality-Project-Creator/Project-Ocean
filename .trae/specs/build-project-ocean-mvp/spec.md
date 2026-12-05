# Project Ocean MVP（Rust + GPUI + ACP）Spec

## Why
用户需要一个多智能体协同的项目管理平台：主智能体统一调度子智能体（编程者、校验者），子智能体按队列/批次执行、必须主动上报完成、由独立校验智能体自动审核，并通过 ACP 接入任意智能体。当前工作区为空仓库，需要先落地一个可无头验证的 MVP，再接 GPUI 界面。

## What Changes
- 新建 Rust cargo workspace：`ocean-core`（领域、上下文存储、文件锁、智能体注册表、提示词）、`ocean-acp`（ACP 客户端）、`ocean-orchestrator`（主智能体编排）、`ocean-cli`（无头入口）、`ocean-ui`（GPUI 桌面界面）、`ocean-mock-agent`（测试替身）。
- 新增编排核心：任务队列与批次调度、子智能体完成确认循环（GOAL 轮询）、文件写入并发锁、校验智能体自动审核与失败回退。
- 新增 ACP 接入：内置 10+ 智能体预设 + 用户手动配置（命令/参数/环境变量），stdio JSON-RPC 子进程传输。
- 新增角色提示词模板（主智能体/编程者/校验者/文档），编程者提示词融合改造后的 Superpowers（去掉人工确认环节）与 Ponytail 效率规则，并要求产出 `AGENTS.md` 与模块 `INDEX.md`。
- 新增项目上下文沉淀目录 `.ocean/`（任务快照、会话记录、文档索引）。
- 新增 `ocean-mock-agent` 测试替身，用于在没有真实智能体时端到端验证编排逻辑。

## Impact
- Affected specs: 无（首个 spec）。
- Affected code: 全新仓库 `/workspace`，无既有代码需要修改。
- 运行环境约束：2 核 / 3G 内存，容器缺 xkbcommon、wayland、vulkan 等 GPUI 运行时依赖。因此 `ocean-core`/`ocean-acp`/`ocean-orchestrator`/`ocean-cli` 必须可无头构建与测试；`ocean-ui` 作为独立 crate，构建依赖系统库，缺失时不得阻塞核心验证。

## ADDED Requirements

### Requirement: 项目与上下文沉淀
系统 SHALL 支持创建项目并将项目上下文沉淀到项目目录下的 `.ocean/`。
#### Scenario: 创建项目
- **WHEN** 用户通过 CLI 或界面创建一个项目并指定根目录
- **THEN** 系统生成项目记录、初始化 `.ocean/`（`project.json`、`tasks.json`、`sessions/`、`AGENTS.md`），并出现在项目列表中
#### Scenario: 上下文可被智能体读取
- **WHEN** 子智能体被派发任务
- **THEN** 系统在提示词中注入项目 `AGENTS.md` 与相关模块 `INDEX.md` 内容，使智能体无需全量扫描仓库

### Requirement: ACP 智能体注册表
系统 SHALL 通过 ACP 接入智能体，内置 10 个以上预设，并允许用户手动填写配置。
#### Scenario: 使用内置预设
- **WHEN** 用户查看智能体列表
- **THEN** 系统展示全部内置预设（名称、启动命令、参数、说明），可直接启用
#### Scenario: 用户手动配置
- **WHEN** 用户填写自定义智能体的命令、参数与环境变量并保存
- **THEN** 系统将其加入注册表、与内置预设合并（同名覆盖），并在后续任务派发中可用
#### Scenario: 配置持久化
- **WHEN** 用户保存智能体配置
- **THEN** 配置写入用户级配置文件，重启后仍然生效

### Requirement: 主智能体编排与子智能体身份
系统 SHALL 由主智能体拆解目标、创建 Project Ocean 自带的子智能体（编程者、校验者）并调度执行。
#### Scenario: 目标拆解
- **WHEN** 用户提交一个项目目标
- **THEN** 主智能体产出结构化任务列表（标题、提示词、角色、写入路径、批次、依赖），无法拆解时回退为单任务
#### Scenario: 子智能体为系统自建
- **WHEN** 任务进入执行
- **THEN** 系统为该任务新建独立的 ACP 会话并注入对应角色提示词，而不是复用宿主智能体自带的子智能体能力

### Requirement: 队列与批次调度
系统 SHALL 支持任务排队、批次执行与并发上限。
#### Scenario: 批次顺序
- **WHEN** 任务被分配到不同批次
- **THEN** 系统按批次序号依次放行，前一批次全部结束后才启动下一批次
#### Scenario: 并发上限
- **WHEN** 排队任务数超过并发上限
- **THEN** 多余任务保持排队状态，直到有执行槽位释放

### Requirement: 完成确认循环（GOAL）
系统 SHALL 仅在子智能体明确上报完成时才将任务标记为完成。
#### Scenario: 主动上报完成
- **WHEN** 子智能体回复完成标记
- **THEN** 系统将任务从"等待完成"推进到"待校验"，并记录上报内容
#### Scenario: 未上报完成
- **WHEN** 子智能体结束一轮回复但未上报完成
- **THEN** 系统继续向其发送状态确认消息并等待，直到上报完成、达到探测上限或超时

### Requirement: 文件系统并发保护
系统 SHALL 避免多个子智能体并发写入同一文件或父子目录。
#### Scenario: 路径冲突串行化
- **WHEN** 两个子智能体声明的写入路径存在重叠（同一文件或目录包含关系）
- **THEN** 系统只授予一个写租约，另一个等待前者释放
#### Scenario: 无冲突并行
- **WHEN** 写入路径互不重叠
- **THEN** 系统同时授予租约，任务并行执行

### Requirement: 校验智能体自动审核
系统 SHALL 在任务完成后由独立校验智能体审核其操作。
#### Scenario: 审核通过
- **WHEN** 校验智能体返回通过结论
- **THEN** 任务标记为已完成，释放其文件租约并记录审核结论
#### Scenario: 审核不通过
- **WHEN** 校验智能体返回问题列表
- **THEN** 任务带着问题说明回到队列重新执行，超过重试上限则标记为失败

### Requirement: 角色提示词与文档产出
系统 SHALL 为每个角色提供优化后的提示词，并要求子智能体产出便于智能体读取的文档。
#### Scenario: 编程者提示词
- **WHEN** 系统创建编程者子智能体
- **THEN** 注入的提示词包含改造后的 Superpowers 工作流（测试驱动、系统化调试、完成前验证）且不含人工确认环节，并包含 Ponytail 效率与审查规则
#### Scenario: 文档产出
- **WHEN** 编程者完成涉及新模块或结构变更的任务
- **THEN** 提示词要求其创建或更新 `AGENTS.md` 与对应模块的 `INDEX.md`

### Requirement: GPUI 项目管理界面
系统 SHALL 提供 GPUI 桌面界面用于项目管理与智能体状态观测。
#### Scenario: 项目管理
- **WHEN** 用户打开界面
- **THEN** 可查看项目列表、创建项目、进入某个项目
#### Scenario: 智能体工作情况可见
- **WHEN** 编排运行中
- **THEN** 界面实时展示每个子智能体的角色、当前任务、状态、输出流与文件锁持有情况
#### Scenario: 智能体配置
- **WHEN** 用户在界面中操作智能体配置
- **THEN** 可选择内置预设或手动填写命令/参数/环境变量并保存

### Requirement: 可无头验证
系统 SHALL 提供不依赖真实智能体与图形环境的验证路径。
#### Scenario: 端到端编排验证
- **WHEN** 开发者使用 mock 智能体运行一个包含多任务、多批次、路径冲突与校验失败回退的目标
- **THEN** 自动化测试断言任务状态流转、锁串行化、完成确认轮询与校验回退均符合预期

## MODIFIED Requirements
无。

## REMOVED Requirements
无。

## 范围外（MVP 不做）
- 非 stdio 的 ACP 传输（HTTP/WebSocket）与远程智能体
- 多用户、权限体系与账号
- 持久化数据库（使用文件 + JSONL）
- 智能体市场/插件分发
- Git 托管平台集成与自动提交推送
