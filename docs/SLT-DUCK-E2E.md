# SLT(Duck) 语法基线与 Phase-1 e2e 重构口径

`dendro-peg` 是 DuckDB v2.0.1 PEG 语法的忠实代码生成复刻，提供两个编译期
profile：`duckdb`（CLI 对齐）与 `sqlite`（SQLite 3.50.4 超集）。它只负责
**识别/拒绝**与 parser-stage 校验，不产生 AST/SQLStatement 或 IR。

统一 IR/emit 的 producer 仍是 `dendro-parse`（SLT = SQLite 方言 lowering）与
`dendro-gate`（`emit_ir.rs`）。SLT(Duck) 语料通过 SQLite 方言路径纳入同一
Phase-1 e2e 门禁：`SQL → IR₁ → SQL′ → IR₂`（忽略 span 逐项相等）；
DuckDB 专有语法在 SQLite lowering 中显式 `Unsupported`，若超出 SQLite parser
则为 parse_error——两类都显式分类，`silent_loss` 必须为 0。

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

## 2. SLT(Duck) e2e 分类（消费端 `dendro-gate/reports/e2e/`）

| 报告 | total | supported | emitted | explicit_unsupported | parse_error | silent_loss |
|---|---:|---:|---:|---:|---:|---:|
| slt_oracle | 274 | 5 | 5 | 216 | 53 | 0 |
| slt_duck_duckdb_smoke | 156 | 11 | 11 | 49 | 96 | 0 |
| slt_duck_sqlite_superset_smoke | 45 | 3 | 3 | 42 | 0 | 0 |

- `supported`：经 SQLite lowering 进入 IR，emit 出的 SQL 重解析并重降后与
  IR₁ 忽略 span 相等；注释/hint 作为 `std.comment`/`mysql.optimizer_hint`
  节点/方言节点保留（SLT 侧注释为 `std.comment`）。
- `explicit_unsupported`：parser 接受但 lowering/emitter 明确返回
  `Unsupported`/0A000（如 SQLite 非 SELECT 语句或未覆盖查询构造）；绝不静默。
- `parse_error`：SQLite parser 不接受的 DuckDB 专有语法（如 PIVOT/QUALIFY/
  STRUCT 等）——属于解析边界，由 `dendro-peg` sqlite superset profile 另行
  验证语法接受度。

## 3. 桥接契约与后续

当前采用的桥接是**语料级/接口级**而非把 `dendro-peg` 代码链接进 IR 管线：

1. `dendro-peg` 保持独立生成解析器与零回归语法基线（含 SQLite superset）；
2. `dendro-peg` 的 `tests/duckdb_feature_smoke.txt`、
   `tests/sqlite_superset_smoke.txt` 与 `dendro-parse` SQLite/SLT 语料作为
   同一组输入进入 `dendro-gate` e2e 分类；
3. `scripts/verify_e2e_slt_duck.py` 同时校验解析器基线报告与 gate e2e 报告，
   任何 `silent_loss != 0` 或基线漂移即失败；
4. 未来若需要把 DuckDB 增强语法直接降为 IR，应在 dendro-ir 注册对应方言
   op、在 dendro-parse 扩展 SLT/DuckDB lowering，并在 gate 发射端落地后
   重跑该门禁——不改变本仓「语法识别 1:1 保真」的职责。

## 4. 复验命令

```sh
./scripts/regen.sh --check
bash -c 'ulimit -v 8388608; CARGO_BUILD_JOBS=1 cargo test --offline'
python3 -I scripts/verify_e2e_slt_duck.py
# 可选全量重跑语法基线（耗时）：
python3 -I scripts/verify_fidelity.py --backend both --jobs 12
python3 -I scripts/verify_sqlite_superset.py --jobs 12
```

遗留边界明确列于 `dendro-gate/docs/E2E-RECONSTRUCT.md` §5：DuckDB 专有语法
当前只到「识别/显式拒绝」层，不承诺全部 DuckDB 语法可进入统一 IR。
