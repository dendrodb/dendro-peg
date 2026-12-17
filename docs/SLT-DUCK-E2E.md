# SLT(Duck) 语法基线与 Phase-1 e2e 重构口径

`dendro-peg` 是 DuckDB v2.0.1 PEG 语法的忠实代码生成复刻，提供两个编译期
profile：`duckdb`（CLI 对齐）与 `sqlite`（SQLite 3.50.4 超集）。除了原有
accept/reject API 外，Rust 生成解析器暴露 **parse-tree API**：

```rust
use dendro_peg_rust_parser::{parse_sql_tree, DialectProfile};
let tree = parse_sql_tree(sql, DialectProfile::DuckDb)?;   // DuckDB profile
let tree = parse_sql_tree(sql, DialectProfile::Sqlite)?;   // SQLite superset
// tree.normalized_sql / tree.tokens / tree.nodes / tree.root
```

`dendro-parse` 的 SLT(Duck) bridge 消费该 parse tree 降为统一 `dendro-ir`：
SQLite 兼容 SQL 保留语义 `std.*` lowering；DuckDB 语法落 `duckdb.rule` /
`duckdb.token` / `duckdb.option` / `duckdb.trivia` 方言节点；byte2byte e2e
再通过 `std.encoding_style` 结构化 chunk 保留全部源字节，由 `dendro-parse`
的 `emit_ir` 还原（不存 raw SQL 单串）。解析/lowering/emit 全部在
`dendro-parse` 直连库，`dendro-gate` 仅处理有 wire 协议的 PG/MySQL。vendor
grammar 未被修改，既有 accept/reject 行为与生成器字节门禁不变。

## 1. 解析器基线（零回归要求）

`python3 -I scripts/verify_e2e_slt_duck.py` 校验并生成
`reports/e2e_slt_duck.json`：

| 基线 | 指标 | 结果 |
|---|---|---:|
| DuckDB profile fidelity（`fidelity_4628.json`） | 4628 corpus 接受/拒绝 1:1 | 3839 accepted / 789 rejected / **0 mismatches** |
| DuckDB feature smoke | 156 条 DuckDB 增强语法 | **156 / 156 accepted**，0 mismatches |
| SQLite superset（`sqlite_superset_4628.json`） | SQLite-legal corpus（C++/Rust） | **4624 / 4624**，gap 0 |
| SQLite syntax-error 保留拒绝 | C++/Rust | **7 / 7** |
| DuckDB feature smoke（sqlite profile） | C++/Rust | **156 / 156** |
| 跨后端 verbose 对拍 | 4787 rows | **0 mismatches** |

`./scripts/regen.sh --check` 另行保证四个生成树（duckdb/sqlite × C++/Rust）
字节级一致。

## 2. SLT(Duck) e2e 分类（`dendro-parse/reports/e2e/`，byte2byte）

| 报告 | total | supported | emitted | explicit_unsupported | parse_error | silent_loss |
|---|---:|---:|---:|---:|---:|---:|
| slt_oracle（duckdb profile） | 274 | 227 | 227 | 0 | 47 | 0 |
| slt_duck_duckdb_smoke（duckdb profile） | 156 | 156 | 156 | 0 | 0 | 0 |
| slt_duck_sqlite_superset_smoke（duckdb/sqlite bridge） | 45 | 45 | 45 | 0 | 0 | 0 |

- `supported`：byte2byte 发射 SQL 与原 SQL 逐字节相等，且重解析重降后 IR
  （忽略 span）逐项相等；全部 parser-accepted 行 `explicit_unsupported=0`。
- `slt_oracle` 的 47 条 `parse_error` 明确归类：约 11 条是 committed 快照源
  自身超长截断的 `INSERT/CREATE`；其余为 `CREATE/USE/MERGE/DROP BRANCH`、
  `DECLARE/CLOSE`、`GRANT/REVOKE`、`FOR SYSTEM_TIME AS OF`、`WITH MATERIALIZED`
  等不在 vendored DuckDB v2.0.1/SQLite profile 语法内的 dendro 扩展管理语法；
  不静默、不伪造。
- 注释、`/*+ ... */` 提示、嵌套 block comment 经 trivia scanner 结构化
  `duckdb.trivia`（`before_token` 锚定）；DuckDB 扩展语法通过 feature 标记
  + rule/token 树保留（含 PIVOT/UNPIVOT、QUALIFY、EXCLUDE/REPLACE/RENAME、
  FROM-first、GROUP BY ALL、LIMIT PERCENT/FETCH、TRY_CAST、struct/map/list/
  lambda、INTERVAL、ASOF/POSITIONAL JOIN、DDL/DML/utility 等）。

## 3. 目标方言 oracle 语义验证

`dendro-parse/scripts/oracle_semantics.py` 将 IR-emitted SQL 在真实目标 CLI 中
与原始 SQL 对比执行结果（setup + query，stdout/退出码）：

| 目标 | 语料 | 结果 |
|---|---|---:|
| DuckDB v2.0.1 CLI | `dendro-parse/tests/oracle/duckdb_semantics.json` | **16 / 16 passed** |
| SQLite 3.50.4 CLI | `dendro-parse/tests/oracle/sqlite_semantics.json` | **5 / 5 passed** |

报告：`dendro-parse/reports/oracle/duckdb_semantics.json`、
`sqlite_semantics.json`。`scripts/verify_e2e_slt_duck.py` 同时校验这些报告
全通过。

## 4. 复验命令

```sh
./scripts/regen.sh --check
bash -c 'ulimit -v 8388608; CARGO_BUILD_JOBS=1 cargo test --offline'
python3 -I scripts/verify_e2e_slt_duck.py
# 可选全量重跑语法基线（耗时）：
python3 -I scripts/verify_fidelity.py --backend both --jobs 12
python3 -I scripts/verify_sqlite_superset.py --jobs 12
```

遗留边界：vendored DuckDB v2.0.1 grammar 之外的新 DuckDB 语法保持显式
parse_error（`slt_oracle` 47 条为截断快照或 dendro 扩展管理语法）；PG/MySQL
的实时执行 oracle 未在本阶段接入（以既有 parser oracle/regress 对齐 +
结构 IR 等价/目标 CLI oracle 为准）。
