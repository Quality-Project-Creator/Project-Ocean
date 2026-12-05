# ocean-cli

无头入口，二进制名 `ocean`。它与 UI 读写同一批文件：`${XDG_CONFIG_HOME:-~/.config}/project-ocean/` 下的项目索引与 agent 注册表，以及各项目根目录下的 `.ocean/`。失败时在 stderr 打印一行 `ocean: error: {err:#}` 并以非零码退出，对畸形输入不 panic。依赖 `ocean-core`、`ocean-orchestrator`、`clap` 4（derive）、`tokio`（`rt-multi-thread` / `signal` / `process`）。

## 模块

| 文件 | 内容 |
| --- | --- |
| `src/main.rs` | 全部实现：clap 定义（`Cli` / `Command` / `ProjectAction` / `AgentsAction` / `RunArgs` / `StatusArgs`）、`dispatch`、各子命令、事件与摘要打印、`resolve_project`、`mock_agent_command`、`slug` |
| `tests/cli.rs` | 端到端测试：用临时 `XDG_CONFIG_HOME` / `HOME` / 工作目录跑真实 `ocean` 二进制 |

## 命令与参数

```
ocean project create <NAME> [--root <DIR>] [--agent <ID>]...
ocean project list [--json]
ocean agents list [--json]
ocean agents add --id <ID> --name <NAME> --command <COMMAND>
                  [--arg <ARG>]... [--env <KEY=VALUE>]... [--description <TEXT>] [--cwd <DIR>]
ocean run --project <ROOT_OR_NAME> --goal <GOAL>
          [--mock] [--agent <ID>] [--concurrency <N>] [--max-probes <N>]
          [--probe-interval-ms <MS>] [--no-verify] [--json]
ocean status --project <ROOT_OR_NAME> [--json]
```

默认值：`--concurrency 4`、`--max-probes 20`、`--probe-interval-ms 30000`；`--mock` 与 `--agent` 互斥。每个帮助屏幕末尾都附带配置文件位置与 mock agent 说明（`EPILOGUE`）。

## 关键函数

```rust
async fn dispatch(cli: Cli) -> Result<ExitCode>;
fn project_create(name: &str, root: Option<PathBuf>, agent_ids: &[String]) -> Result<ExitCode>;
fn project_list(as_json: bool) -> Result<ExitCode>;
fn agents_list(as_json: bool) -> Result<ExitCode>;
fn agents_add(id: String, name: String, command: String, args: Vec<String>,
              env: Vec<String>, description: Option<String>, cwd: Option<PathBuf>) -> Result<ExitCode>;
async fn run_goal(args: RunArgs) -> Result<ExitCode>;
fn status(args: StatusArgs) -> Result<ExitCode>;
fn resolve_project(selector: &str) -> Result<Project>;   // 根目录优先，再按项目名（忽略大小写）
fn mock_agent_command() -> Result<String>;
fn print_event(orchestrator: &Orchestrator, event: &Event, as_json: bool) -> Result<()>;
fn print_summary(summary: &RunSummary, as_json: bool) -> Result<()>;
```

## 验证

```bash
cargo test -p ocean-cli
```

`src/main.rs` 里有 `slug` / `short` / `snake` 的单元测试；`tests/cli.rs` 跑真实二进制，覆盖：创建后列出、坏根目录标 `BROKEN`、未知 agent 被拒、`agents list` 至少 10 个内置、`agents add` 落盘为用户条目、非法 id 被拒且不写文件、`status` 文本与 JSON、`run --mock --no-verify` 跑通、脚本化计划写入 `tasks.json`、`--json` 每行一个对象、有任务失败时非零退出、未知项目 / 缺 `--goal` / 无 agent 的报错。

## 坑与约束

- **`--mock` 的解析顺序**（`mock_agent_command`）：环境变量 `OCEAN_MOCK_AGENT`（非空）→ `ocean` 可执行文件所在目录下的 `ocean-mock-agent` → `<workspace>/target/debug/ocean-mock-agent`（编译期 `CARGO_MANIFEST_DIR/../../target/debug/ocean-mock-agent`）；都找不到就报错并列出试过的路径。
- `--mock` 会把一个 id 为 `mock` 的 `AgentConfig` **插到 `project.agents` 的第 0 位**并用 `AgentAssignment::single("mock")`，这样它优先于项目里恰好同 id 的 agent；`--agent <ID>` 要求该 id 在项目或注册表中已知；都不给时用 `AgentAssignment::for_project`，项目没有 agent 就报错并提示 `--agent` / `--mock`。
- `--project` 先当目录试（含 `.ocean/project.json`），否则在项目索引里按名字（忽略大小写）找；返回的 root 一律转成绝对路径（ACP 要求）。
- `run` 订阅事件并边跑边打印；`Ctrl-C` 会起一个任务反复 `cancel()`（因为 `run()` 开头会清取消标志）直到运行不再处于 `Idle`；事件流 `Lagged` 只打印一行警告，结束后再把残留事件冲刷出来。
- 退出码：被取消或存在非 `Completed` 任务时返回 `ExitCode::FAILURE`，并在 stderr 打印未完成任务数。
- `status` 只读 `.ocean/tasks.json`，不启动任何 agent；它显示的 reason 取自最近一次校验的 issues（持久化任务里没有专门的失败原因字段）。`--json` 会额外注入 `reason` 字段。
- `outln!` 宏把关闭的 stdout（`ocean agents list | head`）当成功，不因 broken pipe panic。
- `agents add` 的 `--env` 必须是 `KEY=VALUE`（key 不能为空）；`--name` 不能为空；写盘前先 `upsert` 校验，非法条目不会落盘。
