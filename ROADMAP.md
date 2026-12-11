# RENKIN Roadmap

更新日: **2026-12-11**
基準リリース: **v1.0.16**（`v1.0.16`）

RENKINは、routeを見つけるだけでなく、どのstock・policy・検証根拠で
採用または棄却されたかを再現可能にするCASP基盤である。探索性能、化学的な
健全性、実行資源、監査可能性を分けて評価し、一つの測定値を全体的な優位性へ
拡大解釈しない。

この文書は**現在の優先順位と完了条件**だけを扱う。実装済み変更は
[CHANGELOG.md](CHANGELOG.md)、詳細な作業記録は[tasks/todo.md](tasks/todo.md)、
凍結測定のraw artifactは`data/comparison/`、公開結果は
[benchmark overview](docs/benchmark.md)を正本とする。

## 現在位置

| 証拠 | 確認できること | 主張しないこと |
| --- | --- | --- |
| Phase 55 r2 独立TEST | 固定した690 target、shared stock、asset、budgetでRENKIN 481/690、AiZynthFinder 4.4.1 32/690。paired差 +65.07 pp（95% CI +61.45〜+68.55） | v1.0.16の再測定、普遍的優位性、実験的成功、whole-cohort速度優位性 |
| 旧VAL-200 | 保存済みnative endpointは134/200対134/200 | 新releaseの結果、同時実行された優位性検定 |
| O8 / v1.0.9 | typed route diagnostics、atom-map receipt、CLI/Python/WASM/MCP capability contract | map補完、汎用route repair、MCPによる任意外部route import |
| v1.0.11–1.0.13 | 時間・探索予算、単段展開、SynPlanner形式の入出力、HTML route report、batch planning | Phase 55 r2の再測定、モデル品質や実験成功の保証 |
| v1.0.16（Issue #296・#72・#41） | route制約を探索の受理境界で判定（`max_routes`枠を消費しない）、MCPの予算引数、`--search-strategy`、Pythonの`retro_generator`と`validate_templates`、出荷corpusでring-context guardを既定`conservative`、条件・収率・文献のexplain/HTML出力 | 探索方式の追加（MCTS/Retro\*は計測の結果見送り）、収率予測、Phase 55 r2の再測定 |
| 4製品cohort `four-tool-20261209-001` | 690 targetを新規凍結し、provenance auditはeligible・blockerなし（[登録](docs/benchmark/four-tool-cohort-registration-20261209.md)） | 結果。凍結cohortは公表用runまで実行しない |
| 到達率の律速の切り分け（2026-12-11、固定100件） | 既定在庫514化合物で12/100。在庫条件だけを緩めると最大86/100まで動き、既定の解は失わない。深さ5→8は+3件、単段template差し替えは純+1件、実在庫100万件の併合は+17件（重原子12以下の仮定と併用しても仮定単独から+2件） | 86/100は仮定による上限で到達率ではない。在庫サイズを増やせば解決するということ |

Phase 55のRSSとtime-to-first-routeは`not_measured`のままである。coverageの
結果を、後から速度比較へ読み替えない。

## 優先順位

| 順位 | Track | Status | 次の成果物 | 完了条件 |
| --- | --- | --- | --- | --- |
| P0 | **K1 Stock coverage** | Active | 到達した小分子が購入可能と判定されるための在庫の中身と照合（在庫tierの選び方、既定在庫との併合、`--small-molecule-terminal`が仮定で得た上限を実在庫で埋める） | 固定100件・同一予算で解けたtargetが+5件以上増え、既存の解を失わない。在庫のサイズではなく中身で説明できること |
| P0 | **M1 MCP route selection** | Active | 検索結果の経路を`route_id`で選び、再検索せずに`validate_route`/`explain_route`が直接扱う（初回リリースは第3段階まで） | 選んだ経路が検索結果とbyte一致で検証・説明され、`route_id`の不一致や失効は明示的なerrorになる |
| P1 | **S1 AND/OR graph search** | Deferred | なし（2026-12の計測で見送り） | 到達率に余地がないため着手しない。無制限A*とbeam 100は同じ12/100で予算3倍でも不変、深さ5→8は+3件。再検討は在庫律速が外れた後 |
| P1 | **R1 Reaction rule extraction pipeline** | Planned | 反応データからルールを抽出・検証・選別し、`--templates`/`templates_path`へ渡すまでの再現可能なpipeline | 入力datasetのrevision、抽出設定、出力hashをmanifestに残し、`renkin doctor templates`/`validate_templates`を通し、同一cohortでの到達率を報告する。単段の質は在庫制約が外れてから効く二次要因（smt12単独69→テンプレ併用75） |
| P1 | **55.0 Four-tool benchmark** | Active | 凍結cohort `four-tool-20261209-001`でのMac検証run（VAL targetのみ）と、Linux機での公表用run | 全armの同一資源条件・入力hash・ring-context policy・raw rowを保存し、未計測値を推測で埋めない |
| P1 | **Issue #296 remainder** | Planned | `max_routes`が大きいときの早期停止、`--beam-width`既定値の見直し | 既定変更は出力が変わる利用者向けのupgrade noteと、同一cohortでの解けた集合の比較を伴う |
| P1 | **55.x Accuracy diagnosis** | Gated | 失敗targetの最初の損失点に対応する単一仮説のA/B | 同一cohort・stock・budgetで、invalid/regressionなしを確認してから採用 |
| P2 | **O8.3 Interop + browser evidence** | Planned | SynPlanner 1.7.0のfield別loss reportと、local input artifact→audit→exportのbrowser導線 | preserved/normalized/inferred/dropped/unsupportedをfieldごとに表示し、remote取得や無断修正をしない |
| P2 | **O8.4 Bounded repair proposal** | Planned | 1〜2 protecting-group familyだけのopt-in修正提案 | 元routeとbefore/after hash、追加stock、残存riskを保持し、全候補を再監査 |
| P2 | **O7 operational validation** | Continuous | 実procedureとsource artifactの追加検証 | 不足量・条件・単位は`not_evaluable`のまま残す |
| P2 | **Upstream compatibility** | Continuous | AiZynthFinder 4.4.1、Syntheseus 0.8.0、SynPlanner fixtureの回帰 | upstream release/tag/assetを固定し、adapterの対応範囲を過大主張しない |

## Track detail

### K1 — stock coverage

2026-12-11に固定100件・同一予算で1軸ずつ緩めて測った結果、解けたtargetを決めて
いたのは在庫（購入可能集合）だった。既定在庫514化合物で12/100、重原子12以下を
買えると見なすだけで69/100、16以下で86/100。緩めたarmは既定の解を完全に包含し、
展開数は逆に減る（16,156→4,143）。一方、深さ5→8は+3件、単段templateの差し替えは
純+1件。

ただし`--small-molecule-terminal`は「重原子N個以下は買える」という仮定による緩和で
実在庫の照合ではないので、86/100は上限であって到達率ではない。実在庫100万件
（eMolecules由来tierを既定在庫に併合）では29/100、重原子12以下の仮定と併用しても
71件で仮定単独の69件から+2件しか動かない。つまり律速は在庫のサイズではなく
**到達した小分子が購入可能と判定されないこと**、すなわち在庫の中身の選び方と
canonical SMILES完全一致の照合である。K1はそこを扱う。

判定基準は固定100件で解けたtargetが+5件以上（2026-12-11合意）。速度や展開数では
採否を決めない。

### S1 / R1 — search and reaction coverage

S1（AND/ORグラフ探索）は上の計測で見送った。無制限A*とbeam 100は同じ12/100を返し、
予算を3倍にしても増えない。既存探索への分子単位の価値backup移植も効果がなかった
（A*で展開数−0.6%、beamでは悪化）。探索方式の置換は到達率の判定基準を満たす見込みが
ないため、在庫律速が外れるまで着手しない。

R1（ルール抽出pipeline）は残す。単段の質は在庫制約が外れてから効き始める二次要因で、
在庫を緩めた状態ではtemplate差し替えが69→75件と効く。既定の探索出力を黙って変えず、
明示的な選択肢として追加する。

### M1 — MCP route selection

agentが検索結果から経路を1つ選び、同じ経路を再検索なしで検証・説明できることを
優先する。経路の受け渡しは`route_id`で行い、任意の外部route import（製品境界の
非目標）には広げない。

### 55.0 — four-tool benchmark / performance receipt

まず比較の定義を固定する。対象tool、revision/model、stock、template、cohort、
CPU/RAM/network制約、cold/warmの扱い、timeout、first-routeの時点、RSSの取得方法を
manifestに書く。両armが完了し、検証scriptがrow completenessとinput hashを確認して
初めて比較値を出す。Phase 55 r2のcoverage結果は置換しない。

### O8.3 — interoperability and browser evidence

RENKINの役割は第三のroute schemaを作ることではない。外部routeを受けた際に、
何を保持し、正規化し、推定し、落とし、未対応としたかを明示する。入力artifactは
content hashと変換履歴を持ち、browserではlocal-by-defaultを維持する。

### O8.4 — bounded repair

修正は診断の後段であり、標準探索の暗黙挙動にしない。候補は明示opt-in、限定family、
固定予算で生成し、元routeと併記する。条件妥当性、収率、実験可否を推測しない。

## Release discipline

- 版上げは、ひとまとまりの機能・docs・CHANGELOG・全binding回帰を含む候補commitに対して行う。
- `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、format、package、Python、WASM、MCP、docsを変更範囲に応じて検証する。
- benchmark、公開、registry publish、GitHub Releaseの成功は別々に記録する。ローカルtestだけで公開済みとは扱わない。
- 新しいbenchmarkは、測定中のrevision/configurationを凍結する。結果が悪いこと自体を理由に設定を差し替えない。

## 製品境界と非目標

- **chematic**は分子・reactionの低レイヤ、RENKINはroute graph、search、stock policy、audit receiptを担当する。第二のparserやreaction engineを作らない。
- stock identityはstandardize後のcanonical SMILES完全一致であり、substructure matchではない。
- auditの`pass`/`fail`/`partial`は実験的成功、収率、安全性、規制適合を表さない。
- WASMの取消はWorker terminate/respawnであり、coreの協調的cancel APIではない。
- MCPはstdioの公開tool surfaceに限定し、任意の外部route upload/importを暗黙には提供しない。

## Evidence

- [Phase 55 r2 result](docs/benchmark/phase55-r2-result-20260916.md)
- [Metric truth table](docs/benchmark/phase55-metric-truth-table.md)
- [O7 operational validation](docs/benchmark/o7-operational-validation-20260916.md)
- [Trusted route operations](docs/guides/trusted-route-operations.md)
- [MCP capability contract](docs/guides/mcp.md)
