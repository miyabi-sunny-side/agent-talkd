# 設定と移行

通常の導入は[README](../README.md)を参照してください。既存環境の設定確認と移行のための文書です。

## 環境変数

### アプリ設定

次の設定は `daemon` 起動時に読みます。待受アドレスは `0.0.0.0` 固定です。

| 変数 | 用途 | 必須・既定値 | 値の扱い |
|---|---|---|---|
| `PORT` | HTTP 待受ポート | 任意、未設定時 `5002` | ASCII 数字だけの `1`〜`65535`。空文字、空白・符号付き、範囲外、非 UTF-8 はエラーで起動停止。 |
| `LOG_LEVEL` | stderr に出すログのレベル | 任意、未設定時 `info` | 小文字の `off` / `error` / `warn` / `info` / `debug` / `trace`。空文字、空白付き、大文字、モジュール別フィルター、非 UTF-8 など不正値は `info`。 |
| `DATA_DIR` | スニペット・起動プリセット・紐付け JSON の保存先 | 任意、未設定時は `$XDG_DATA_HOME/agent-talk` または `$HOME/.local/share/agent-talk` | 空文字は未設定扱い。初回起動時に既定の `snippets.json` と `presets.json` を作成。 |
| `TASK_SERVER_URL` | `task-server` の Streamable HTTP MCP エンドポイント（例: `http://127.0.0.1:5005/mcp`） | 任意、未設定時は未連携 | 空文字は未設定扱い。未設定・不正値・到達不可時もエラーにせず未連携／空として応答。 |

旧 `AGENT_TALK_HTTP_ADDR` と `AGENT_TALK_HERDR_SOCKET` は参照しません。ログ設定も `AGENT_TALK_LOG_LEVEL` や `RUST_LOG` は参照せず、`LOG_LEVEL` のみです。廃止した設定への互換 fallback はありません。

### OS・CLI の実行環境

| 変数 | 用途 | 必須・既定値 | 未設定・不正値の扱い |
|---|---|---|---|
| `HOME` | daemon が読む native 会話履歴の基点（`$HOME/.codex/sessions`、`$HOME/.claude/projects`）と、既定の Herdr socket（`$HOME/.config/herdr/herdr.sock`） | daemon では必須、アプリの既定値なし | 未設定は起動エラー。空文字・相対パス・存在しないパスは起動時に検証せず、履歴取得や Herdr への接続時に解決・読み取りできなければエラー。 |
| `HERDR_SOCKET_PATH` | 接続する Herdr socket | 任意 | 空でなければ最優先で使う。接続できなければ画面にエラーを表示する。 |
| `HERDR_SESSION` | 接続する Herdr の名前付きセッション（`$HOME/.config/herdr/sessions/<名前>/herdr.sock`） | 任意 | `HERDR_SOCKET_PATH` が無い時に使う。どちらも無ければ既定のセッション。 |
| `PATH` | update の `curl` の実行ファイル探索 | update で必要、アプリの既定値なし | OS の探索規則に従う。見つからない・実行できない場合は update がエラー。 |
| `TMPDIR` | update のダウンロード・展開用一時ディレクトリ（`tempfile` 経由） | 任意、未設定時は OS の一時領域 | [Rust の `temp_dir`](https://doc.rust-lang.org/std/env/fn.temp_dir.html) に従う。指定先へ一時ディレクトリを作成できなければ update はエラー。 |

agent-talk の `update` / `--help` / `--version` はアプリの設定読込を行いません。`curl` は起動元の環境を継承します。

### Herdr への接続

agent-talk は Herdr の socket API（改行区切りの JSON）へ直接接続し、`herdr` コマンドは実行しません。socket は Herdr の CLI と同じ順（`HERDR_SOCKET_PATH`、`HERDR_SESSION`、既定のセッション）で選びます。Herdr が起動していない間も HTTP は起動し、画面に接続エラーを表示します。

実装の参照先: [設定読込](../src/config.rs)、[コマンド振り分け](../src/main.rs)、[Herdr API 呼び出し](../src/herdr.rs)、[履歴読込](../src/history.rs)、[更新処理](../src/update.rs)。

## 対応とセッションの接続

Herdr が agent として返す全ての CLI が宛先です。CLI の種類、native session の登録、状態で宛先を断りません。宛先は Herdr の端末 ID と agent の種類で見分け、送信の直前に同じ相手かを確かめます。端末が入れ替わった・別の CLI に替わった相手へは送らず、下書きを保持して理由を表示します。

手紙は Herdr の `agent.prompt` で届けます。Herdr が断った場合（承認待ちの `agent_blocked` など）は、その理由を表示します。Herdr が原文入力を受け付けても、CLI の処理完了を意味しません。送信途中の接続切断で受付が確認できない場合は、会話を確認してから再送してください。自動再送や永続キューはありません。

「会話」の取得元は相手ごとに決まります。Codex と Claude Code で、Herdr の integration hook が native session ID / path を報告している場合は、各CLIのJSONLからuser / assistantのテキストを表示します。
保存先はCodexの`~/.codex/sessions`、Claudeの`~/.claude/projects`です。tool の内部応答や推論内容は表示しません。
それ以外の相手は、Herdr が保持する端末の出力を表示します。直近の1000行は Herdr の `recent` で読み、それより前は「前の出力」で、pane の表示位置を一時的に動かして読み、元の位置へ戻します。表示中の新しい出力は、変わり得る末尾だけを差分で取得します。

手紙に添えた画像は`~/.cache/agent-talk/images`（所有者のみ読み書き可）に保存し、保存から24時間後にdaemonが削除します。
削除はdaemonの起動時と10分ごとに行い、このディレクトリの`image-`で始まる通常ファイルだけを対象にします。
同じホストの同じユーザーで動くCLIが、本文のパスから読み取れます。

native 履歴は直近から開き、「古い会話」「新しい会話」で長い履歴をページ単位に辿れます。各取得は最大2 MiB、最大500メッセージです。新着は差分取得します。

過去を読んでいる間の更新や再接続で読み位置を保持し、「最新へ戻る」で直近末尾へ戻れます。

表示は最大 1000 件 / 4 MiB の本文までとし、上限では既存の表示を保持してページ移動を案内します。
巨大な単一記録や壊れた記録の省略は画面に示します。ページ再読込は同じセッションの直近から再開します。
履歴が利用できない場合は端末画面を代替の報告として扱わずエラーを表示します。

Herdr には、相手の照合と prompt 送信を一つにまとめる操作がありません。照合直後に同じ pane の相手が入れ替わる短い競合窓は残ります。Herdr 自身も、agent がその pane を離れていれば入力を断ります。名前による曖昧な宛先解決は行いません。

「会話」は返答を遡って読む機能、「画面」は Herdr の端末表示を定期取得して出先から様子を確認する機能です。取得元と更新は独立しており、会話を取得できなくても「画面」を開けます。詳しくは [会話履歴と端末画面の取得責務](history-ownership.md) を参照してください。

## 旧 broker からの移行

エージェント間通信、`agent-talk-mcp`、peer API、UDS broker、mailbox、journal 中継、ack、呼び鈴を廃止しました。旧 MCP 登録と関連 helper / 起動設定を削除し、通常の Herdr integration hook を配布してください。旧構成を配布したサービス定義やCLI設定から解除します。新規導入ではこの移行は不要です。

旧 journal は自動削除・再生・移行しません。過去の非実行記録として必要なら保存できます。新しい指示は既存 CLI の履歴だけに残ります。旧 `*.sock` と `*.http.sock` は旧 daemon 停止後に運用側で片付けられます。新 daemon は broker socket や状態ディレクトリを作りません。

