---
name: agent-talkd Web UI
version: 8
description: >
  Sumi / Yuki 6-layer design rules, Logo B brand mark, and Herdr-inspired
  2-pane layout specification for the agent-talkd web client.
---

# agent-talkd — Web UI Design Rules

## 1. 雰囲気と密度

- **視覚言語**: Sumi（暗色・墨、既定）と Yuki（明色・雪）の純ニュートラルな無彩色を基調に、静かなスレート青を主色（`primary`）へ配する。装飾グラデーション・過剰な影・常時アニメーションを排し、面明度差・境界線・余白比率・文字段差で階層を伝える。
- **密度**: 高密度〜標準の運用コックピット。余計な飾りや重複表示を削ぎ落とし、左一覧で各 pane の状態と稼働を即座に判別し、右面で選択中 pane との対話・生端末操作へ集中できる引き算レイアウトとする。
- **書体と等幅数値**: UI 書体は `system-ui, sans-serif` とし、Web フォントを持ち込まない。件数・時刻・経過時間・端末寸法・ステップ番号・コードは等幅書体および等幅数字（`tabular-nums`）で揃える。

## 2. テーマと 6 層カラートークン

3 択制（自動（システム） / ライト（Yuki） / ダーク（Sumi））。保存キーは `localStorage` の `agent-talkd:theme`（`system` / `light` / `dark`）。初回描画のちらつきを防ぐため、`<head>` 冒頭の同期スクリプトで `data-theme` を適用し、`system` 時は属性を外して `prefers-color-scheme` へ委ねる。

| 層 | トークン | Sumi（暗色・既定） | Yuki（明色） | 用途 |
|---|---|---|---|---|
| 面 | `--surface` | `#131517` | `#f6f7f8` | 基準面、詳細メイン面、PC サブヘッダー |
| 面 | `--surface-subtle` | `#1a1d20` | `#edeff2` | アプリヘッダー、PC サイドバー、コンポーザー帯 |
| 面 | `--surface-raised` | `#22262a` | `#ffffff` | カード、メッセージ面、選択行、モーダル、メニュー、副ボタン |
| 面 | `--surface-sunken` | `#0e1012` | `#f0f2f4` | 入力欄、X-ray ツールログ、コード面、くぼみ領域 |
| 面 | `--scrim` | `rgba(0, 0, 0, 0.6)` | `rgba(28, 32, 36, 0.4)` | モーダル背面の遮蔽幕 |
| 文字 | `--on-surface` | `#eceff2` | `#1c2024` | 主本文、見出し、操作ラベル、アイコン |
| 文字 | `--muted` | `#97a0aa` | `#586069` | 補足メタ、入力ラベル、補助ボタン文字 |
| 境界 | `--border-subtle` | `#2d3238` | `#dcdfe4` | 1px 区切り線、ヘッダー・サイドバー境界、カード・モーダル外枠 |
| 境界 | `--border-control` | `#6d757f` | `#818891` | ボタン・入力欄・ラジオ等の操作部品枠（3.0:1 以上） |
| 操作 | `--hover` | `rgba(255, 255, 255, 0.06)` | `rgba(28, 32, 36, 0.06)` | 無彩色のホバー重ね色 |
| 操作 | `--active` | `rgba(255, 255, 255, 0.11)` | `rgba(28, 32, 36, 0.11)` | 無彩色の押下重ね色 |
| 主色 | `--primary` | `#7aa5d8` | `#2c4e78` | 主操作塗り、フォーカス枠、選択左バー・タブ下線、子稼働スピナー |
| 主色 | `--on-primary` | `#0d1a29` | `#ffffff` | `primary` / `primary-hover` 上の文字・アイコン |
| 主色 | `--primary-hover` | `#92b7e2` | `#213d60` | 主操作のホバー塗り |
| 主色 | `--primary-subtle` | `rgba(122, 165, 216, 0.16)` | `rgba(44, 78, 120, 0.10)` | 小さな選択状態の淡い面 |
| 主色 | `--link` | `#7fb0e5` | `#1d5a9e` | 本文中リンク |
| 意味色 | `--success` | `#4ac47c` | `#176d3b` | 完了状態・正常接続の前景色 |
| 意味色 | `--success-subtle` | `#152d20` | `#e7f5ec` | 完了・成功の淡い背景 |
| 意味色 | `--on-success` | `#0a2114` | `#ffffff` | `success` 塗り上の文字 |
| 意味色 | `--warning` | `#e5a93b` | `#8f5900` | 実行中状態・端末制御中の前景色（黄・琥珀専用） |
| 意味色 | `--warning-subtle` | `#2d2310` | `#fdf2d8` | 実行中・注意の淡い背景 |
| 意味色 | `--on-warning` | `#211604` | `#ffffff` | `warning` 塗り上の文字 |
| 意味色 | `--danger` | `#f26d6d` | `#b42921` | 承認待ち・エラー・破壊的操作の前景色・枠・ホバー塗り |
| 意味色 | `--danger-subtle` | `#361a1b` | `#fbeae8` | 承認待ち・失敗・破壊的操作の通常背景 |
| 意味色 | `--on-danger` | `#290a0a` | `#ffffff` | `danger` 塗り上の文字 |

- 生端末領域はテーマを問わず固定暗色（`--terminal-bg: #0e1012` / `--terminal-fg: #eceff2`）とする。
- 5 状態は独自状態色を増やさず、6 層トークンのみで表現する:
  - 承認待ち（`blocked`）: `danger` の塗りドット＋状態名
  - 子稼働中（`subagent_running`）: `primary` の薄い全円トラック＋上/右弧スピナー＋状態名
  - 実行中（`working`）: `warning` の塗りドット＋状態名
  - 完了（`done`）: `success` の塗りドット＋状態名
  - 待機（`idle`）: `muted` の中抜きリング＋状態名

## 3. タイポグラフィ・余白・角丸

- **タイポグラフィ 6 役割**: `h1` 20px/600 (1.3)、`h2` 16px/600 (1.35)、`body` 15px/400 (1.6)、`label` 14px/500 (1.3)、`body-sm` 13px/400 (1.5)、`caption` 12px/400 (1.4)。
- **余白スケール**: `4 / 8 / 12 / 16 / 24px`（項目内 ≤ 8px < 項目間 12px < セクション間 24px）。
- **角丸**: 小部品 `6px`、カード・メッセージ面 `8px`、モーダル・メニュー `12px`、バッジ・ドット `9999px`。
- **影**: 浮遊レイヤー（ドロップダウンメニューとモーダル）の `0 8px 32px rgba(0, 0, 0, 0.25)` のみに限定する。

## 4. レイアウトと空間予算

- **PC（広幅 `>= 960px`・常時 2 ペイン）**:
  - **アプリヘッダー**: 高さ `48px`・1 行固定・`surface-subtle`・下 `1px border-subtle`。左にロゴ B（20×20）と `agent talk`（`h2` 16px/600）、右に主要操作のみを置き、状態サマリーピルを重複配置しない。
  - **左サイドバー**: 固定幅 `300px`・`surface-subtle`・右 `1px border-subtle`。既定は workspace 別の縦並びとし、上部は状態フィルタ・控えめな接続表示・並び切替のみに絞る。各 pane 行は `1px border-subtle` の区切り線リストとし、選択行のみ `surface-raised`＋左 `3px primary` バー、承認待ち行のみ `danger-subtle`＋左 `3px danger` バーで示す。
  - **右メインペイン**: `surface` 背景。サブヘッダー（高さ `44px`・`surface`・下 `1px border-subtle`）に pane 名・workspace・状態・`2px primary` 下線のアンダーラインタブ・オーバーフローメニューを置く。
  - ページ全体は `100dvh` 固定で外側の二重スクロールを出さず、左一覧と右本文が独立に縦スクロールする。
- **モバイル（狭幅 `< 960px`、最小対応幅 `320px`）**:
  - 単一ペイン構成。ヘッダーは `48px` 1 行に収め、一覧は `surface-raised`＋`1px border-subtle`＋`8px` 角丸の 1 列カード一覧とする。一覧切替やスニペット挿入はボトムシートで扱い、横スクロールはページ全体に出さない。
- **会話ストリームと X-ray**:
  - エージェント発言は `surface-raised`＋`1px border-subtle`、ユーザー発言は `surface-raised`＋`1px border-subtle`＋左 `3px primary` バーとし、全面色塗りを避ける。
  - サブエージェント X-ray カード内のツールログ・コード面は `surface-sunken` を使う。

## 5. 操作階層・部品と安全境界

操作部品は 4 階層で視覚重みを分け、画面あたりの Primary は **最大 1 つ** に絞る。

- **Primary**: 画面唯一の主操作（対話画面では送信、モバイル一覧では先頭の承認待ち続行、モーダルでは確定ボタン）。`primary` 塗り・`on-primary` 文字、ホバーは `primary-hover`、押下は `primary-hover`＋`active` 重ね色。
- **Secondary**: 通常の副操作（ヘッダーの新規起動、画面を開く、タブ切替外操作）。`surface-raised`・`1px border-control` 枠・`6px` 角丸・最小高さ `36px`。ホバーと押下は無彩色の `hover` / `active` 重ね色のみを用いる。
- **Quiet / Icon**: 補助操作とアイコンボタン（36×36）。透明背景・枠なし、ホバーは `hover`・押下は `active`。アイコンは 24×24・線幅 `2px`・`currentColor` の単一 SVG 辞書で管理し、絵文字や記号で代用しない。
- **Destructive / 承認強調**: 破壊的操作および PC での承認待ち即時操作は `danger-subtle` 面＋`1px danger` 枠＋`danger` 文字とし、ホバーで `danger` 塗り・`on-danger` 文字へ切り替える。
- **無効状態**: `opacity: 0.5` に加えて `border-style: dashed` と `cursor: not-allowed` を併用する。
- **入力欄・モーダル・テーマ設定**:
  - 入力欄は `surface-sunken`・`1px border-control` 枠・`6px` 角丸・可視ラベル（`caption`/`muted`）。フォーカス時は外側の輪郭を重ねて二重枠にせず、枠自身を `2px` 相当の `primary` 単線（`border-color: primary` + `box-shadow: 0 0 0 1px primary`、`outline: none`）で示す。
  - モーダルは `surface-raised`・`1px border-subtle`・`12px` 角丸・`16px` 余白・最大高さ `80dvh`、`Escape` と遮蔽幕で閉じてトリガーへフォーカスを戻す。
  - テーマ設定のラジオ選択肢は最小高さ `44px`・`border-control` 枠・選択時は `primary` 枠＋`primary-subtle`、roving `tabindex` と矢印/Home/End キー操作に対応し、選択しても確認できるようモーダルを閉じない。
- **安全原則**:
  - ライフサイクル上排他な状態は単一スロットで切り替える。
  - 一覧の各行に破壊的な終了ボタンを置かず、終了操作は詳細のオーバーフローメニュー内から確認ダイアログを経て実行する。
  - 承認待ちの即時操作は続行と詳細を開く 2 択に絞る。

## 6. アクセシビリティ

- 全テーマの組み合わせで通常文字 4.5:1 以上、操作部品枠（`border-control`）・UI 部品・フォーカス枠（一般操作部品は `2px solid primary` + `outline-offset: 2px`、外枠を持つ入力欄は `2px` 相当の `primary` 単線枠）3.0:1 以上を保つ。
- 状態は色だけで伝えず、形（ドット・スピナー・中抜きリング）・状態名・ARIA 属性を併用する。
- すべての操作部品にキーボード到達性を確保し、エラーは `role="alert"`、状態変化は `role="status"` / `aria-live="polite"` で通知する。
- `prefers-reduced-motion: reduce` ですべてのアニメーションとトランジションを停止する。

## 7. アプリマーク（ロゴ B：ペイン＆プロンプト）

PWA ホーム画面アイコン・favicon・ヘッダー左端のブランドマークに共通の「ペイン＆プロンプト」意匠を用いる。

- **構成**: 左に 3 段のペイン列（中央のみ主色ハイライト）、右にコマンドプロンプト（`>`＋`_`）。
- **PWA / Favicon（512×512）**: 背景 `#131517`、非選択ペイン `#48515c`、選択ペインと `_` `#7aa5d8`、`>` `#eceff2`。maskable 版は中心基準 `scale(0.875)` で直径 80% 安全円内に収め、`manifest.webmanifest` と `<meta name="theme-color">` は `#131517` に統一する。
- **ヘッダー内インラインマーク（20×20）**: テーマ連動トークン（非選択ペイン `--border-control`、選択ペインと `_` `--primary`、`>` `--on-surface`）で描画する。

## 8. アンチパターン

- 固定帯を 2 段以上へ膨らませて本文領域を圧迫すること、および固定ヘッダーとサイドバーで同じ状態件数を重複表示すること。
- 1 画面に Primary ボタンを 2 個以上並べること、または黄・琥珀系（`warning`）を `primary` に使うこと。
- ホバー表現に主色ティントや `filter: brightness()` を使うこと、塗り面文字へ面トークンを流用すること。
- 絵文字アイコン・トークン外の生 hex・ページ全体の横溢れ・固定レイアウト外側の縦スクロールバーを発生させること。
- 送信受付を完了と誤認させる表示や、宛先セッション変更後に旧下書きを別セッションへ流用すること。
