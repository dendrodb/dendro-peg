# ADR: DuckDB PEG grammar 的 pristine vendor / overlay 修改兼容设计

- 状态：Accepted（Phase 1 设计；Phase 3 已按本 ADR 落地 SQLite overlay/profile/lexer/parser-stage 策略，见 §11）
- 日期：2026-12-16
- 适用范围：dendro-peg 的语法规则、keyword/lexer 扩展、parser-stage semantic 校验，以及
  DuckDB v2.0.1 的兼容性门禁与升级流程。

## 1. 背景与问题

dendro-peg 的目标是忠实复刻 DuckDB v2.0.1 的 PEG parser，同时为未来的 SQLite 兼容
dialect 提供可审计的扩展路径。直接修改 vendored `.gram` / keyword `.list` 会带来三个
问题：

1. 上游升级（重新 vendor 新 DuckDB tag）时无法区分“上游基线”和“本地兼容改动”；
2. 为 SQLite 放宽语法（例如 typeless column、`AUTOINCREMENT`、`[quoted]` identifier）
   很容易意外改变 DuckDB 合法输入的 parse 结果或 PEG ordered-choice 选择；
3. 如果靠手写 parser/预处理器/正则补丁来“修 SQLite”，parser 行为就不再由 grammar +
   keyword lists 驱动，无法保证与未修改 DuckDB 的 1:1 对照和长期可维护性。

因此需要一个显式的、版本化的、可回归验证的规则修改模型。

## 2. 决策

采用 **pristine vendor + 显式 overlay + 编译期 dialect profile + parser-stage 策略 +
双 oracle/不变量门禁**：

1. `grammar/duckdb-v2.0.1/` 永远保持上游原样（只有 `.gram`、`.list`、上游 MIT LICENSE、
   PROVENANCE、MANIFEST）；不在此目录内改任何一行。
2. 所有规则改动以 `grammar/overlays/*.overlay`（未来 SQLite 兼容）或
   `grammar/cli-shell/*.overlay`（DuckDB CLI 自带 grammar extension）的形式存在，
   由 Rust grammar compiler 应用；规则仍经同一个 PEG parser/validator/codegen 编译成
   C++（或未来 Rust）解析器，不在运行时读取 `.gram` 文件。
3. 生成三个（可更多）编译期 profile，而不是在一个 parser 里用运行时手写分支：
   - **pristine**：只有 vendor 的 `.gram` + `.list`（DuckDB library PEG 基线的核心语法）。
   - **cli-parity**：pristine + `grammar/cli-shell`，等价于未修改 DuckDB v2.0.1 CLI
     （CLI 启动时执行 `CALL add_grammar_extension('shell')`）。
   - **sqlite**（Phase 2+）：cli-parity + `grammar/overlays/sqlite-*.overlay`，仅在该
     profile 内启用；DuckDB profile 永远不加载 SQLite overlay。
4. 语法可接受、但由 DuckDB `PEGTransformer` 抛出的 `ParserException`（在 CLI 中同样显示为
   `Parser Error:`）不作为 grammar patch 处理，而是建模为**显式、dialect-gated 的
   parser-stage 语义策略**（当前见 `runtime/src/checks.cpp`）。SQLite 模式的策略放宽必须
   在 sqlite profile 生效，不影响 DuckDB 模式。
5. 任何修改都必须通过双 oracle、语料 golden、生成物可复现检查；无法满足不变量的修改不进
   vendor，也不被隐藏为 ad hoc 预处理。

## 3. 目录与产物约定

```
grammar/
  duckdb-v2.0.1/              # pristine upstream v2.0.1（git 冻结 + MANIFEST.sha256）
    statements/*.gram
    keywords/*.list
    LICENSE-DUCKDB
  cli-shell/                  # DuckDB CLI ShellGrammarExtension（独立 overlay，CLI 对齐必需）
    0001-shell-cli.overlay
  overlays/                   # 未来 SQLite 兼容 patch（Phase 1 为空）
    README.md
    NNNN-<topic>.overlay      # 文件名决定应用顺序（稳定排序）
generated/duckdb-v2.0.1/      # 当前 cli-parity 产物（可审、与 codegen --check 一致）
  duckdb_peg_parser.{hpp,cpp}
  inlined_grammar.gram        # pristine 合并文本 + 追加的 overlay 注释记录
reports/
  duckdb_sqlite_diff.json     # 未修改 DuckDB CLI vs SQLite 合法语料的 gap 量化
  fidelity_4628.json          # 生成 C++ parser 与 DuckDB CLI 的 1:1 验证
```

`MANIFEST.sha256` 固定 vendor 文件哈希；`PROVENANCE.md` 记录 upstream repo/tag/commit。
Phase 1 已验证 pristine 合并文本与 DuckDB v2.0.1 的
`src/include/duckdb/parser/peg/inlined_grammar.gram` 字节完全一致（78849 bytes / 2461 行）。

### 3.1 Overlay 格式（当前实现）

`.overlay` 是 UTF-8 文本，每行一条指令（`#` 注释，行尾 `\` 续行），操作对应 DuckDB
`GrammarChange` 的结构化修改：

| 指令 | 语义 | 典型用途 |
|---|---|---|
| `add-rule <Name> <- <expr>` | 新增规则（不可重名） | SQLite 新语句/子规则 |
| `replace-rule <Name> <- <expr>` | 替换已有规则定义（dialect profile 内） | 给既有规则追加可选后缀（谨慎） |
| `add-choice <Rule> <- <expr>` | 在 ordered choice **末尾**追加备选 | 新关键字-leading 语法 |
| `prepend-choice <Rule> <- <expr>` | 在 ordered choice **最前**插入备选 | 同前缀的更具体备选，必须证明对 DuckDB 合法输入回退 |
| `remove-choice <Rule> <- <expr>` | 删除精确匹配的备选 | 尽量不用；必须配 golden |
| `replace-choice <Rule> <- <old> => <new>` | 替换精确匹配的备选 | 特定备选改写，仅在 sqlite profile |

应用顺序为所有 overlay 文件名的稳定字典序；应用后重新执行与 `inline_grammar.py` 等价
的校验：重复规则、未定义引用、未使用规则 warning、keyword reserved/unreserved 冲突、
`bare_label` 属于 unreserved/column-name 集合、keyword 规则只含 LITERAL/REFERENCE/CHOICE
等。任何 overlay 语法/语义错误使 codegen 失败，不产出半成品。

Keyword 扩充不维护第二套 keyword 表：通过 overlay 修改
`UnreservedKeyword` / `ColumnNameKeyword` / `TypeNameKeyword` / `FuncNameKeyword` /
`ReservedKeyword` 等规则（`add-choice`/`prepend-choice` 或替换规则），然后由
`KeywordMaps::from_grammar` 从 grammar 规则自动推导 keyword flags 和 literal table，与
DuckDB 的 `ParsedGrammarKeywordHelper` 同路径。新增 keyword 会同时影响 tokenizer 的
KEYWORD/IDENTIFIER 分类和 identifier mask，必须由不变量门禁验证不会让 DuckDB 合法输入
的 token 分类/匹配发生变化。

Lexer 扩展（例如 SQLite `[identifier]`）如果无法用 grammar 规则表达，则采用显式的
**dialect-gated tokenizer 扩展**（独立 profile 的 tokenizer 配置/代码，仍由 Rust codegen
生成常量表，不写 SQL parser 规则）：只改变 sqlite profile 的词法阶段，DuckDB profile 的
tokenizer 逐字节保持与上游一致。Phase 1 尚未启用任何 lexer overlay。

## 4. Ordered-choice 与冲突策略（PEG 尤其重要）

PEG 的 `/` 是确定性的 ordered choice，没有 CFG 歧义回溯：一旦前面的备选成功，后面
不会重试。因此 overlay 遵守以下规则：

1. **优先追加（add-choice）**：新 SQLite 语句/子句若以 DuckDB 当前不接受的 token/关键字
   开始，放在规则 choice 末尾；DuckDB 合法输入先命中原备选，不改变行为。
2. **同前缀更具体备选优先（prepend-choice）**：例如
   `PrimaryKeyConstraint` 已有 `'PRIMARY' 'KEY'`，SQLite 要接受
   `PRIMARY KEY ON CONFLICT ...` / `PRIMARY KEY DESC`。若新备选写成完整的前缀+后缀序列，
   放在前面时，DuckDB 合法输入（没有后缀）会让新备选在 REQUIRE 后缀处失败、回退到旧
   备选；这是安全的，但必须用 baseline golden 证明所有 DuckDB 合法输入仍走旧路径。更偏好
   用 `replace-rule` 把原规则写成 `原定义 可选SQLite后缀?`，语义上只是“扩大接受集”，
   但会改变 parse tree 形状，必须检查 AST/语义校验兼容。
3. **不要改变旧备选能匹配的 Token 序列**：如果扩展会消耗原语法里属于后续子句/alias 的
   token（如把 `ON` 等保留字变成通用表达式），必须放进上下文专用规则（例如只在
   `PragmaAssign` 的 RHS 允许 SQLite `ON/OFF`），而不是修改全局 `Expression`/literal 表。
   否则 `JOIN ... ON ...`、`ON CONFLICT` 等现有 DuckDB 输入可能被贪婪吃掉。
4. **不得静默 remove/replace**：`remove-choice`/`replace-choice` 仅允许在 sqlite profile，
   且必须附带：
   - SQLite oracle 新接受的语料样例；
   - baseline profile 对 DuckDB 合法集（4628 corpus + 156 feature smoke + DuckDB 测试子集）
     的 1:1 无回归证明；
   - golden diff（见 §5）。
5. 任何 overlay 改动都先跑 `scripts/regen.sh --check` 与双 oracle；不接受在 C++ 生成代码里
   手工改规则逻辑。

## 5. 不变量与门禁

### I1. Vendor 完整性
- `grammar/duckdb-v2.0.1/` 只读；CI/脚本校验 `MANIFEST.sha256`。
- `inlined_grammar.py` 等价合并文本对 pristine 必须与 upstream 生成物一致
  （当前为 78849 bytes；`cargo test -p dendro-peg-codegen` 有长度/结构断言，
  `scripts/regen.sh --check` 校验生成物）。
- 不将整棵 DuckDB 源码带入本仓库；只 vendor 必要 grammar/keyword + MIT attribution。

### I2. Grammar compiler 校验与可复现生成
- 所有规则经过与 `inline_grammar.py` 等价校验（duplicate/undefined/unused、keyword
  reserved/unreserved 冲突、bare-label 子集、macro 参数数量、REGEX 仅在 terminal override
  的不可达规则体中存在等）。
- 生成物（`generated/<profile>/`）必须可由 `scripts/regen.sh` 确定性重建；
  `--check` 逐字节比较，generated C++ 进入 git 便于 review。
- 生成 C++ 中不含运行时读取 `.gram`/文件系统/网络的逻辑；规则调用图由 IR 直接展开成
  静态函数和 literal 表。

### I3. DuckDB 1:1 baseline（无 SQLite overlay）
- **cli-parity profile** 与未修改 DuckDB v2.0.1 CLI 在全量 SQLite 合法语料
  （2234 compat + 2394 SQLite-legal regress = 4628）和 DuckDB feature smoke（156）上
  accept / `Parser Error:` 分类差异必须为 **0**（当前 `reports/fidelity_4628.json`:
  corpus 4628/789 rejected 完全一致、mismatches 0；smoke 156/0 mismatches；Rust 测试另覆盖
  tokenizer/语义 edge cases）。
- **pristine profile**（不应用 `cli-shell`）保持 DuckDB library PEG 核心语法；不得加入任何
  SQLite 放宽。它与 cli-parity 的差异只允许来自已 vendor 的 `cli-shell` overlay
  （bare expression/table name 语句）。
- 语法接受但 DuckDB PEGTransformer 以 `ParserException` 拒绝的输入（503 条语料）通过
  `runtime/src/checks.cpp` 的显式语义校验对齐；校验必须逐条对应上游 transformer 逻辑，
  不得凭样例写特判。
- DuckDB 合法输入的定义以 unmodified CLI 分类为准：Catalog/Binder/Conversion/IO 等
  `Parser Error:` 之外的错误视为 parser 接受（`reports/duckdb_sqlite_diff.json`）。

### I4. Overlay 非回归与双 oracle
- **Dual oracle**：
  1. DuckDB v2.0.1 CLI（`Parser Error:` 分类 + 未来 AST golden）；
  2. SQLite 3.50.4 oracle（`sqlite_oracle.json` / 真实 sqlite CLI）。
- 对 sqlite profile：
  - 任何 baseline 接受的 DuckDB 合法输入必须仍被 sqlite profile 接受，且将来接入 AST
    transformer 后 parse/AST 结果必须一致（当前第一阶段是 recognition parse tree；门禁为
    acceptance + 对同一 DuckDB-valid 语料的选择路径/树签名对比，禁止 overlay 改变其匹配
    路径）。
  - SQLite 语料的 parser gap 以 `reports/duckdb_sqlite_diff.json` 为起点（789/4628；
    其中语法 286、parser-stage 语义 503），overlay 必须让 gap 单调下降并冻结 residual
    gap golden（每条 residual 必须有明确原因/优先级，不允许静默扩大）。
  - 新 SQLite 语法进入 `tests/duckdb_feature_smoke.txt` 同级的 SQLite smoke 集；每条都在
    SQLite CLI（合法）与 DuckDB baseline（不得被误接受，除非原本 DuckDB 就接受）上双验。
- 不变量门禁顺序：`vendor hash` → `grammar validate` → `regen --check` → `cargo test`
  （含 g++ 编译生成 parser）→ `verify_fidelity.py`（baseline 0 diff）→
  `duckdb_sqlite_diff.py`（gap 量化不恶化）→ overlay 专项 smoke。

### I5. 可审计/可升级
- 每个 overlay 文件名带序号和主题，文件内注释记录来源、设计理由和冲突分析；
  `inlined_grammar.gram` 尾部以注释记录 applied overlays，便于 diff。
- 生成文件头部带 `AUTO-GENERATED` 标记；不手改 generated，必须改 Rust/overlay 后重生成。

## 6. 升级 DuckDB 版本流程

1. 更新 `grammar/duckdb-vX.Y.Z/`（新 tag/commit），重写 `PROVENANCE.md` 与
   `MANIFEST.sha256`；不改动旧目录直到迁移完成。
2. 运行 Rust loader，确认 pristine 合并文本与上游新 tag 的 `inlined_grammar.gram`
   字节一致；若上游修改了合并规则顺序/格式，先更新 loader 测试。
3. 重生成 pristine + cli-parity 产物；运行 `cargo test` 与 `verify_fidelity.py`
   （4628 语料 + feature smoke + edge cases）；若上游 PEGTransformer 新增/修改了
   ParserException，先在 `checks.cpp` 中同步移植对应校验和单测，再更新预期计数。
4. 重放 `grammar/cli-shell`（检查上游 `tools/shell/shell_grammar_extension.cpp` 的
   GrammarChange 是否变化），更新 overlay 内容与来源注释。
5. 将 `grammar/overlays/` 的 SQLite overlay 逐个 rebase 到新 vendor：
   - 规则名/选择项因上游改变而失配时，overlay 解析器会明确报错（不存在或 choice 不匹配）；
   - 每次 rebase 后重跑双 oracle、baseline 非回归和 gap golden；
   - 不允许通过手改生成 C++ 绕过失配。
6. 所有步骤原子提交，最后更新 `reports/duckdb_sqlite_diff.json`、
   `docs/DUCKDB-SQLITE-DIFF.md` 与 `reports/fidelity_4628.json`。

## 7. 具体 SQLite 兼容修改设计示例

以下均为**设计**（Phase 1 未启用 SQLite overlay）；每条都给出修改面、放置策略与风险。
括号内为当前 baseline gap 数量（来自 `reports/duckdb_sqlite_diff.json`）。

| # | SQLite 输入 | 修改面与设计 | Ordered-choice / 冲突风险 | 门禁/后续 |
|---|---|---|---|---|
| 1 | `CREATE TABLE t(a, b)` typeless column（471） | 不改 grammar（`ColumnDefinition <- Identifier Type? GeneratedColumn? ColumnConstraint*` 已接受）；在 sqlite profile 关闭 `TransformColumnDefinition` 的 “must have a type” 校验或默认注入 affinity。 | 无语法歧义；风险在 AST/类型推导语义。 | DuckDB profile 保留拒绝；sqlite AST 将 typeless 映射到 SQLite affinity；未来 AST transformer 测试。 |
| 2 | `CREATE TABLE ... STRICT` / `WITHOUT ROWID`（STRICT 70；WITHOUT ROWID 相关若干） | 在 `CreateColumnList` 后追加 dialect-only `SqliteTableOptions?`（`STRICT` 与 `WITHOUT ROWID` 可组合），或把 `CreateTableStmt` 替换为带可选后缀的 sqlite 版本。 | `STRICT` 在 DuckDB column-list 后本应报错；作为 optional suffix 只在 sqlite profile 扩大接受集。不可把 `STRICT` 放进全局 ColumnConstraint（会与列名/约束混淆）。 | baseline 全部 DuckDB-valid CREATE TABLE 走原路径；SQLite `STRICT` smoke；illegal `STRICT` 位置仍拒绝。 |
| 3 | `INTEGER PRIMARY KEY AUTOINCREMENT`（16） | 在 `ColumnConstraintElement`/`ColumnConstraint` 末尾追加 `SqliteAutoincrement <- 'AUTOINCREMENT'`（仅 sqlite profile），或在 `PrimaryKeyConstraint` sqlite 版本接受可选 `AUTOINCREMENT`。 | `AUTOINCREMENT` 目前不在 DuckDB 合法输入该位置出现，append 安全；不要把 `AUTOINCREMENT` 加进 keyword 保留字导致其他 identifier 位置变化；若加 keyword 分类需双 oracle 验证。 | SQLite `INTEGER PRIMARY KEY AUTOINCREMENT` / `AUTOINCREMENT` 非主键非法输入测试；DuckDB baseline 仍拒绝。 |
| 4 | `CREATE TRIGGER ... BEGIN ... END`（BEGIN 41） | 保留现有 `TriggerBody <- Insert/Update/Delete/Merge`；在 `TriggerBody` 末尾追加 `SqliteTriggerBody <- 'BEGIN' (SqliteTriggerStatement ';')* 'END'`（限定 DML/SELECT 子集，避免把任意 `Statement` 里嵌套的 `BEGIN` 事务误吞）。同时按需补 SQLite `WHEN`（`SqliteTriggerWhen?` 在 body 前）。 | **高风险**：`BEGIN` 同时是 DuckDB TransactionStatement 关键字；必须只在 `TriggerBody` 上下文扩展，不能污染全局 `Statement`；PEG 无回溯，`TriggerBody` 现有 alternatives 在 `BEGIN` 处失败后再尝试新 alt（append 安全）。注意 `;` 被 tokenizer 产生为 TERMINATOR literal，需在 grammar 用 `';'` 字面量匹配；触发器体内 `;` 处理与语句切分要专项测。 | SQLite trigger nested statements、`WHEN`、无 BEGIN 旧语法回归；确保 DuckDB valid trigger 不进入新规则。 |
| 5 | `PRAGMA foreign_keys = ON` 等（ON 23） | 只在 `PragmaAssign` RHS 增加 dialect-only `SqlitePragmaValue <- 'ON' / 'OFF' / ...` 备选（或在 `PRAGMA` 语句层面增加专用参数规则），不要将 `ON` 加入通用 `Expression`/`Literal`。 | **高风险**：ON 是 JOIN/ON CONFLICT 等大量上下文的保留字；加进通用表达式会改变现有 DuckDB 语法树/贪婪匹配。上下文内新增 choice 可避免。还要处理 `PRAGMA name = 'value'` / `PRAGMA name(value)` 与 DuckDB `PragmaAssign` / `PragmaFunction` 的优先级。 | DuckDB `PRAGMA` 与 JOIN/ON CONFLICT 回归全覆盖；SQLite pragma 列表测试（含无等号/布尔/字符串）。 |
| 6 | `INSERT OR REPLACE|IGNORE ... ON CONFLICT ...`（12）；`INSERT OR FAIL`（INTO 2） | 前 12 条 grammar 已接受，是 `TransformInsertStatement` 的 parser-stage 语义冲突：在 sqlite profile 放宽（SQLite 语义允许 `INSERT OR ...` 与 upsert 组合的冲突处理）；`OR FAIL/ABORT/ROLLBACK` 则给 `OrAction <- InsertOrReplace / InsertOrIgnore` 追加或扩展 SQLite-only `InsertOrAction` 备选（append；这些组合 DuckDB 当前不接受）。 | 若把 `OR FAIL` 等新关键字加入 `InsertOrAction`，只影响 INSERT 上下文；不要改变现有 `InsertOrReplace/InsertOrIgnore` 的 transform 结果。语义放宽必须按 dialect 开关，不允许 DuckDB profile 受影响。 | baseline `INSERT`/upsert corpus 1:1；SQLite `INSERT OR FAIL ...` 及 upsert 语义测试。 |
| 7 | `PRIMARY KEY(a COLLATE NOCASE DESC)` / `ORDER BY` 约束（COLLATE 10, DESC 4） | 在 sqlite profile 用 `replace-rule` 扩展 `TopPrimaryKeyConstraint` / `TopUniqueConstraint` 的列列表为 `SqliteIndexedColumn <- ColId SqliteCollate? SqliteSortOrder?`；或者新增 sqlite 专用约束备选（同前缀更具体，`SqlitePrimaryKeyConstraint` 先于旧规则尝试并整体成功/失败）。 | 同前缀：`PRIMARY KEY (` 后旧规则只接受 `ColId`，遇到 `COLLATE`/`DESC` 会失败；若用新备选必须放在旧备选之前（prepend/新规则），且新备选在不含 COLLATE/DESC 时必须等价回退。`COLLATE` 也是表达式操作符，必须限制在 column constraint 上下文。 | 大量 SQLite index/constraint corpus；DuckDB `CREATE TABLE`/`ALTER` 回归；检查 transformer 对选项的 AST 映射。 |
| 8 | `[quoted identifier]`（`[` 6） | 不是 grammar 规则问题，而是 lexer：SQLite 允许 `[` ... `]`（以及 `"..."`/`` `...` ``/单引号等差异）。在 sqlite profile 增加 dialect tokenizer 扩展，把 `[` 起始的 quoted identifier 以 IDENTIFIER token 产出（并在 sqlite lexer 中保留 DuckDB `[` 数组语法不冲突的规则）。 | **高风险**：DuckDB 合法输入 `ARRAY[...]` / `[...]` list 字面量 / `SliceExpression` 都用 `[`；同一输入在两种 dialect 下 token 化不同，因此绝不能在 cli-parity/DuckDB profile 启用，只能独立 profile。需要明确 SQLite 模式下 `[` 的 hex? 不，列表不存在；但表达式 `a[1]` SQLite 不支持而 DuckDB 支持—dialect 隔离。 | 新增 lexer 单测 + SQLite corpus 双 oracle；确认 DuckDB profile token 流逐字节不变；生成的 tokenizer 扩展也由 codegen 产出/审计。 |
| 9 | `UPDATE OR IGNORE t SET ...`（t 23）；`ROLLBACK TO/RELEASE/SAVEPOINT inner/outer`（inner/outer/TO） | `UpdateStatement` 的 sqlite 版本允许 `OrAction?` 放在 `'UPDATE'` 之后（可用新语句规则/替换 rule，但仅 sqlite profile）；事务控制给 `TransactionStatement` 追加 sqlite 专用 `ROLLBACK TO ...` / `SAVEPOINT` / `RELEASE` 备选，注意 `inner`/`outer` 当前被 DuckDB 当作保留/特殊词（错误 near inner/outer）而非普通 Identifier，需要同步评估 keyword 表。 | `UPDATE OR ...` 的 `OR` 后必须限定 SQLite conflict action；避免把 `UPDATE OR` 解析成表名 `OR`。`SAVEPOINT`/`RELEASE` 是 SQLite-only 关键字，追加到 `TransactionStatement`/`Statement` 末尾；`inner`/`outer` 如果来自 identifier mask 限制，不能简单放宽全局 identifier（会改变 DuckDB JOIN 语法），要在 sqlite 事务目标规则内允许。 | baseline 事务/UPDATE 回归；SQLite savepoint/trigger/update corpus smoke；关键字冲突表快照。 |
| 10 | `INDEXED BY` / `JOIN ... WHERE` 无 ON / `CREATE INDEX temp.temp...`（BY 21, where 8, . 6） | 在 sqlite profile 为 `TableRef`/`FromClause` 追加 parse-only `INDEXED BY <identifier>` 提示（丢弃/忽略语义）以及允许 SQLite join 后 `WHERE` 绑定（SQLite 将 WHERE 作为 join constraint 的一部分）；`CREATE INDEX` 允许 qualified table/index schema 形式。 | `INDEXED BY` 跟表 alias 冲突：`TableAliasWithoutAs` 可能把 `INDEXED` 当 alias；必须在 alias 规则之前/内部显式处理，或限制 alias 不吞 `INDEXED`。WHERE 在 FROM 后、GROUP 前的语法边界要确保不改变 DuckDB `JOIN ... ON` 选择。 | 用 SQLite corpus `join_default`/`select_default` 子集做增量 gap golden；DuckDB FROM/JOIN smoke 全回归。 |

以上示例说明了核心原则：**能通过 parser-stage 策略放宽的不改 grammar；必须改 grammar 的
放在 overlay、最小化上下文、保持 DuckDB profile 的规则/选择顺序不变；lexer 差异单独
dialect profile，不污染全局 token 化**。

## 8. 如何避免 ad hoc parser 修改

- 禁止在 C++/Rust runtime 里手写 SQL 识别分支、正则匹配语句结构或临时字符串
  preprocess；所有语法接受性来自编译后的 PEG IR（vendor + overlays）。
- Runtime 只包含：
  1. 与 DuckDB v2.0.1 源码逐逻辑移植的 tokenizer/matcher/normalize（含来源注释与 MIT
     attribution）；
  2. 通用 PEG 组合执行与 packrat memo；
  3. 与上游 `PEGTransformer` 一一对应的 parser-stage semantic 校验（每个校验有测试和来源
     注释；当前 Phase 1 覆盖语料可观察的 503 条 + CLI shell 检查 + 常用窗口帧规则）。
- 任何新增 parser-stage 校验必须先在上游 DuckDB 源码找到对应 `ParserException`，或明确
  标记为 dialect policy 并配双 oracle 证据；不允许针对单条测试 SQL 加特判。
- 生成代码可审：`generated/*/duckdb_peg_parser.cpp` 为纯静态函数 + literal/rule 表，
  `inlined_grammar.gram` 保留合并输入与 overlay 注释；`scripts/regen.sh --check` 保证
  生成物与输入一致。
- 升级/扩展以 profile 为单位，不维护“万能 parser + 一堆 if dialect”的隐式行为。

## 9. 后果与未决事项

- 正面：上游 vendor 可无痛替换；SQLite 扩展可逐条增量验收；DuckDB 1:1 可机械验证；
  ordered-choice 冲突显式暴露在 overlay 评审中。
- 代价：SQLite 模式需要维护 overlay 与若干 dialect-gated semantic 策略；某些 lexer 差异
  （`[identifier]`、引号/字符串规则）需要独立 tokenizer profile；每个新 DuckDB tag 需要
  rebase overlay 与重跑双 oracle。
- Phase 1 尚未实现：`grammar/overlays/` 的 SQLite 规则、sqlite dialect profile 的
  tokenizer/C++ 生成、AST transformer；当前仅有规则/profile/overlay 接口骨架、pristine +
  cli-parity 生成器和 0-diff 验证。后续阶段按 §6/§7 落地，并保持本 ADR 的不变量。

## 10. Phase 2 implementation note (Rust backend/runtime)

This note is additive; it does not change the decisions or invariants above.
The Rust codegen backend (`crates/codegen/src/rust.rs`) and safe Rust runtime
(`crates/runtime`, compiled generated parser in `crates/parser`) now implement
the Phase 1 IR/overlay pipeline for a second output language.  Both backends
consume the same expanded grammar, literal table, keyword maps and terminal
overrides; both trees are regenerated deterministically by `scripts/regen.sh`
(`--check` covers `generated/` and `generated-rust/`).  The Rust runtime is a
direct port of `runtime/src/*.cpp` (same tokenizer/matcher/normalize/check
semantics and messages) and produces 0 differences against the unmodified
DuckDB v2.0.1 CLI on the 4628 corpus + 156 feature smoke
(`reports/fidelity_4628_rust.json`), matching the C++ backend baseline
(`reports/fidelity_4628.json`).  The C++ backend/runtime remains the bootstrap
oracle; future dialect/overlay work must keep both backends in lockstep and
rerun the dual-backend fidelity gate.  See `docs/ARCHITECTURE.md` and
`docs/DEVIATIONS.md`.


## 11. Phase 3 implementation note (SQLite superset profile)

This note is additive; the invariants/decisions above remain in force.  The
SQLite superset profile is now implemented as a separate compile-time profile
and does not alter the duckdb (CLI-parity) profile:

- **Overlays**: `grammar/overlays/sqlite-*.overlay` (thematic files, applied in
  filename order only for `--profile sqlite`) add SQLite table options
  (`STRICT`/`WITHOUT ROWID`), column/table constraint extensions
  (`AUTOINCREMENT`, conflict clauses, `COLLATE`/`ASC`/`DESC`, `DEFERRABLE`,
  bare `CONSTRAINT name`), `ON CONFLICT` target expressions/chaining,
  `INSERT OR <conflict-action>`, `UPDATE OR`, PRAGMA `ON`/`OFF` values,
  `INDEXED BY`/`NOT INDEXED`, JOIN without ON/USING, generalized `IS <expr>`,
  qualified index names, SQLite trigger `WHEN`/`BEGIN ... END` bodies and
  `SAVEPOINT`/`RELEASE`/`ROLLBACK TO`.  Keyword additions (`TRUE`/`FALSE`/
  `BINARY` to `ColumnNameKeyword`, `ANY` to `TypeNameKeyword`) go through the
  grammar keyword rules so `KeywordMaps`/literal flags/identifier masks remain
  derived (no second keyword table).  Existing alternatives remain first where
  ordering matters; `replace-rule` is used only for optional suffix/list
  broadening or where SQLite extends an existing sequence, with acceptance
  gates below.
- **Lexer profile**: `DialectProfile::Sqlite` enables SQLite bracket-quoted
  identifiers (`[name]`) through the explicit `PROFILE_CONFIGS` /
  `ProfileConfig` table in both runtimes, not SQL rules.  Because DuckDB also
  uses brackets for lists/slices, the documented deterministic disambiguation
  keeps DuckDB bracket tokenization when the bracket content contains `,`/`:`
  or is empty (`INT[]`), and emits a bracket identifier otherwise (see
  `docs/SQLITE-SUPERSET.md`).
- **Parser-stage policy**: `validate_semantics_with_profile` skips the DuckDB
  PEGTransformer checks that SQLite's parser accepts as syntax (typeless
  columns, `OR`+`ON CONFLICT`, FK `CASCADE`/`SET NULL`/`SET DEFAULT`, duplicate
  CTE names, `?0` parameter numbering, `DISTINCT`/`ALL` arity, window
  definition/reference/frame/in-window checks).  The qualified UPDATE SET target
  check is deliberately kept because SQLite itself rejects `SET t.col = ...`
  (one of the 7 SQLite syntax-error rows).  The duckdb profile keeps every check
  unchanged.
- **Dual backend / dual oracle gates**: `scripts/regen.sh --check` covers both
  profiles × both backends; `scripts/verify_sqlite_superset.py` verifies
  4624/4624 SQLite-legal accepts (gap 0), 7/7 SQLite syntax-error rejects,
  156/156 DuckDB smoke accepts, 0 DuckDB baseline mismatches, 789 baseline
  rejects resolved to 0 legal gap (785 accepted + 4 SQLite-invalid rejected),
  and C++/Rust verbose parity on all 4787 rows.  See
  `docs/SQLITE-SUPERSET.md` and `reports/sqlite_superset_*.json`.
