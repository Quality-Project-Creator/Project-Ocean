#!/usr/bin/env bash
# Project Ocean 门禁单一真源：本地与 CI 都只调用本脚本，避免两边命令漂移。
# 用法：
#   scripts/verify.sh          无头门禁：fmt → clippy → build → test
#   scripts/verify.sh --ui     仅 ocean-ui 类型检查（需要 GPUI 系统库）
#   scripts/verify.sh --all    无头门禁 + ocean-ui 类型检查
#   OCEAN_VERIFY_UI=1 scripts/verify.sh  等价于 --all
set -euo pipefail

usage() {
    cat <<'EOF'
用法: scripts/verify.sh [--ui | --all]

  (无参数)  无头门禁: cargo fmt --all -- --check
                      cargo clippy --locked --all-targets -- -D warnings
                      cargo build --locked
                      cargo test --locked（根目录单次调用）
  --ui      仅 cargo check -p ocean-ui --locked
  --all     无头门禁 + cargo check -p ocean-ui --locked

环境变量 OCEAN_VERIFY_UI=1 等价于追加 --ui。
EOF
}

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

RUN_HEADLESS=1
RUN_UI=0
case "${1:-}" in
    "" | --headless) RUN_HEADLESS=1; RUN_UI=0 ;;
    --ui) RUN_HEADLESS=0; RUN_UI=1 ;;
    --all) RUN_HEADLESS=1; RUN_UI=1 ;;
    -h | --help) usage; exit 0 ;;
    *)
        printf '未知参数：%s\n\n' "$1" >&2
        usage >&2
        exit 2
        ;;
esac
if [ "${OCEAN_VERIFY_UI:-0}" = "1" ]; then
    RUN_UI=1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

PASSED=()
TEST_STEP_RAN=0
TEST_TOTAL=0

fail() {
    printf '\n✗ 门禁失败：%s\n' "$1" >&2
    exit 1
}

# gate <标题> <命令...>：打印当前门禁，任一步失败立即终止。
gate() {
    local title="$1"
    shift
    printf '\n==> %s\n    $ %s\n' "$title" "$*"
    if ! "$@"; then
        fail "$title（命令：$*）"
    fi
    PASSED+=("$title")
}

# 测试门禁必须自己解析输出：只跑通命令不够，还要证明测试真的执行了。
# 这一步同时跑两个守卫测试，改提示词模板或注入预算时不要绕过它们：
#   预算守卫 crates/ocean-core/tests/budget_guard.rs（注入量相对基线增长即失败）
#   漂移测试 crates/ocean-core/src/prompts.rs::the_templates_agree_with_the_contract_tokens
gate_test() {
    local log="$TMP_DIR/cargo-test.log"
    local result_lines total
    TEST_STEP_RAN=1
    printf '\n==> cargo test --locked（根目录单次调用）\n    $ cargo test --locked\n'
    if ! cargo test --locked 2>&1 | tee "$log"; then
        fail "cargo test --locked"
    fi
    PASSED+=("cargo test --locked")

    result_lines="$(grep -c 'test result:' "$log" || true)"
    total="$(sed -n 's/.*test result: ok\. \([0-9][0-9]*\) passed.*/\1/p' "$log" |
        awk '{ s += $1 } END { print s + 0 }')"
    printf '    test result 行：%s，通过用例合计：%s\n' "$result_lines" "$total"
    if [ "$result_lines" -eq 0 ]; then
        fail "元断言失败：输出里没有任何 test result 行，测试步骤可能没有真正执行"
    fi
    if [ "$total" -le 0 ]; then
        fail "元断言失败：通过用例合计为 $total，门禁被静默跳过"
    fi
    TEST_TOTAL="$total"
}

if [ "$RUN_HEADLESS" -eq 1 ]; then
    gate "cargo fmt --all -- --check" cargo fmt --all -- --check
    gate "cargo clippy --locked --all-targets -- -D warnings" \
        cargo clippy --locked --all-targets -- -D warnings
    gate "cargo build --locked" cargo build --locked
    gate_test
    if [ "$TEST_STEP_RAN" -ne 1 ]; then
        fail "元断言失败：测试步骤没有执行"
    fi
fi

if [ "$RUN_UI" -eq 1 ]; then
    gate "cargo check -p ocean-ui --locked" cargo check -p ocean-ui --locked
fi

printf '\n==> 门禁汇总\n'
if [ "${#PASSED[@]}" -gt 0 ]; then
    for g in "${PASSED[@]}"; do
        printf '    ✓ %s\n' "$g"
    done
fi
if [ "$TEST_STEP_RAN" -eq 1 ]; then
    printf '    测试通过合计：%s\n' "$TEST_TOTAL"
fi
printf '全部门禁通过。\n'
