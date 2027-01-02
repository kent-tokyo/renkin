# RENKIN

**他ツールが出した逆合成routeも監査できます。** Rustで実装した、ローカル実行のroute監査・逆合成計画ツールです。

[English](README.md) · [中文](README_zh.md) · [公式サイト](https://renkin.dev/ja) · [ドキュメント](https://kent-tokyo.github.io/renkin/) · [Playground](https://kent-tokyo.github.io/renkin/playground/)

[![Rust coverage](https://codecov.io/gh/kent-tokyo/renkin/branch/main/graph/badge.svg?flag=rust)](https://app.codecov.io/gh/kent-tokyo/renkin)
[![Ask DeepWiki](docs/assets/ask-deepwiki.svg)](https://deepwiki.com/kent-tokyo/renkin)

## 使い慣れたplannerはそのまま、routeを監査する

`renkin audit-route`は、AiZynthFinder、Syntheseus、SynPlanner、RENKINのrouteを読み込み、同じ決定論的な検査にかけます。route構造、**自分のstock**に対するleaf、exportにatom-mapped reactionがある場合のforward replay、由来情報を確認します。

```bash
renkin audit-route route.json --stock stock.smi --output human
```

エージェントは[MCPサーバー](https://kent-tokyo.github.io/renkin/guides/mcp/)の`audit_route`から同じ検査を呼び出せます。[ブラウザで試す](https://kent-tokyo.github.io/renkin/playground/?demo=aizynthfinder) · [監査ガイド（英語）](https://kent-tokyo.github.io/renkin/guides/audit-other-planners/)（対応入力、確認済みバージョン、判定が保証しないこと）

RENKINは、target SMILESから指定したbuilding blockまでのrouteを**探索**することもできます。

現行リリースは **v1.0.19**。RENKINは**pure Rust**（後述）で、CLI、Rust crate、Python、MCP、ブラウザWASMを提供します。
標準plannerは24のhand-crafted ruleを持ちます。native buildは402化合物のstockを埋め込み、
WASMは152化合物のcompiled-in setを使います。stockが重要なrunでは明示的に指定してください
（[詳細](https://kent-tokyo.github.io/renkin/guides/default-stock/)）。

## pure Rust

RENKINがコンパイルするcrateはすべてRustです。既定のビルドでも、どのプラットフォームでも、任意featureの裏でも、C/C++/アセンブリをビルドする依存はありません。RDKitもBoostもCMakeもCツールチェーンも不要で、`cargo build`だけでビルドできます。CIは全manifestの解決済み依存グラフを毎PRで検査します（`scripts/check_pure_rust.py`）。

この表現が含まないもの：Python版は手元のCPython向けのextension moduleであり、配布バイナリは他のRustプログラムと同様にOSのCライブラリと結びつきます（Linuxの`musl`版は静的リンク、`gnu`版はglibc 2.35以降が必要）。どちらもRENKINがビルドするものではなく、WASMビルドはCと一切結びつきません。`scripts/`配下の開発用スクリプトはPythonで、ビルドには含まれません。ルールと、それによって見送った選択は[Pure Rustガイド（英語）](https://kent-tokyo.github.io/renkin/guides/pure-rust/)にあります。

## インストール

```bash
pip install renkin
cargo add renkin
npm install renkin
```

## まず使う

aspirinを探索します。

```bash
renkin --target "CC(=O)Oc1ccccc1C(=O)O" --depth 5 --beam-width 100
```

Pythonでも同じengineを呼び出せます。

```python
import json, renkin
routes = json.loads(renkin.find_routes("CC(=O)Oc1ccccc1C(=O)O", depth=5))
report = json.loads(renkin.audit_route(open("route.json").read(), format="auto"))
```

## 用途別の入口

| 用途 | 参照先 |
| --- | --- |
| ブラウザだけで探索・監査 | [Playground](https://kent-tokyo.github.io/renkin/playground/) · [WASM API](https://kent-tokyo.github.io/renkin/api/wasm/) |
| アプリケーション連携 | [Python](https://kent-tokyo.github.io/renkin/api/python/) · [Rust](https://docs.rs/renkin) |
| ローカルagent workflow | [MCPガイド](https://kent-tokyo.github.io/renkin/guides/mcp/) |
| private stock・証跡を含む監査 | [監査](https://kent-tokyo.github.io/renkin/guides/audit-reproducibility-contract/) · [policy](https://kent-tokyo.github.io/renkin/guides/private-stock-policy/) |

CLI、Python、WASM、modern MCPは、各surfaceの実効上限をcapability payloadで公開します。private inputは、利用者が明示的にexportしない限りローカルに留まります。

## 範囲とbenchmarkの読み方

監査結果はevidenceであり、実験成功・収率・安全性を保証しません。stock identityはstandardize後のcanonical SMILES完全一致で判定し、外部modelやimportしたrouteを無検証では採用しません。

登録済みPhase 55 shared-stock TESTでは、固定したcohort、stock、asset、budgetの下でRENKINは481/690（69.71%）、AiZynthFinder 4.4.1は32/690（4.64%）のstrict routeでした。この値は普遍的なCASP優位性、実験的妥当性、全cohortでの速度優位性を示すものではありません。[結果record](https://kent-tokyo.github.io/renkin/benchmark/phase55-r2-result-20260916/)を確認してください。

## 開発

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

カバレッジのバッジは、標準機能で実行するRust workspace（CLIを含む）の行カバレッジです。PythonとWASMはこの値に含みません。

貢献方法は[CONTRIBUTING.md](CONTRIBUTING.md)、優先課題は[ROADMAP.md](ROADMAP.md)、変更履歴は[CHANGELOG.md](CHANGELOG.md)を参照してください。

## ライセンス

MIT。詳しくは[LICENSE](LICENSE)。
