# HTTP API

起動済みのagent-talkへ接続するクライアント向けの参照です。
起動とアクセス範囲は[README](../README.md)、環境設定は[設定と移行](operations.md)を参照してください。
まず`GET /api/hello`で接続を確認し、`GET /api/agents`から対象の識別子を取得します。

| 操作 | API |
|---|---|
| health / version | `GET /api/hello` |
| Herdr 内の pane の一覧 | `GET /api/agents` |
| 起こせる agent の種類 | `GET /api/kinds` |
| 新しい pane で agent を起こす | `POST /api/panes` |
| pane を閉じる | `POST /api/panes/close` |
| workspace を閉じる | `POST /api/workspaces/close` |
| 名前を変える | `POST /api/rename` |
| 対象 CLI の会話（native 履歴） | `GET /api/conversation?pane=<pane>&session=<session_id>` |
| 会話の前後ページ | 同 URL に `before=<cursor>` または `after=<cursor>`（排他） |
| 対象の端末の出力 | `GET /api/terminal?pane=<pane>&terminal=<terminal_id>&session=<session_id>`（任意で `from=<row>` または `to=<row>`） |
| 現在画面 | `GET /api/screen?pane=<pane>&terminal=<terminal_id>`（任意で `session=<session_id>`、`format=ansi`） |
| 原文メッセージ入力 | `POST /api/messages` |
| キーを押す | `POST /api/keys` |
| 文字を打つ | `POST /api/input` |
| 手紙に添える画像の一時保存 | `POST /api/images?pane=<pane>&session=<session_id>` |
| スニペット管理 | `GET / POST / PUT / DELETE /api/snippets`（`/{id}` 指定も可） |
| 起動プリセット管理 | `GET / POST / PUT / DELETE /api/presets`（`/{id}` 指定も可） |
| pane / タブと task-server ラベルの紐付け | `GET / PUT / DELETE /api/bindings`（`/{target}` 指定も可） |
| task-server の候補・ready 件数・タスク要約 | `GET /api/tasks/summary`（任意で `project`・`tag`・`ready_only`） |

## 対象の一覧

`GET /api/agents` は Herdr の全ての pane を `agents` に返します。agent の居ない pane は `harness` が空文字です。各項目の `session_id` は Herdr の端末 ID と agent の種類から作る識別子で、送信・取得の宛先確認に使います。`workspace_id`・`tab_id` が所属を示し、`workspaces`・`tabs`（`id`・`workspace_id`・`label`）が見出しです。
`conversation` は返答の読み先です。`native` は `GET /api/conversation`（Codex・Claude Code で履歴の所在が Herdr に報告されている場合）、`terminal` は `GET /api/terminal` で読みます。`terminal` の相手に `/api/conversation` を呼ぶと `terminal_conversation`（409）を返します。
`status` は Herdr の状態をそのまま返します。

## 端末の出力

Herdr が描画した端末の行を返します。行番号は Herdr が保持する最も古い行を0とします。
応答は`start`（`rows[0]`の行番号）、`rows`（行の文字列）、`live`（表示中の画面の先頭行。これより前の行は変わりません）、`captured_at`です。

- 指定なし: 直近の最大1000行。
- `from=<row>`: その行から末尾まで。追記の取得に使います。1000行より離れている・行番号が合わない場合は直近を返すため、`start`で確認します。
- `to=<row>`: その行の手前の最大1000行。直近1000行より前は、pane の表示位置を一時的に動かして読み、元の位置へ戻します。

## 現在の画面

画面取得は最大256 KiBです。取得前後の端末・セッションの一致を確認します。
応答の識別子は`pane_id`、`terminal_id`、`session_id`です。
表示内容は`text`、形式は`format`、取得時刻は`captured_at`（epoch milliseconds）に入ります。
`format=ansi`を付けると、Herdrの色の制御シーケンスを含む`format: "ansi"`の表示（上限1 MiB）を返します。

## メッセージの送信

送信は`Content-Type: application/json`を指定します。本文の例:

```json
{"pane_id":"w1:p3","session_id":"一覧の識別子","body":"原文"}
```

本文は最大 32 KiB、空白だけの本文と改行・タブ以外の制御文字を拒否します。成功応答は `{"status":"submitted","via":"prompt"}`。承認待ちで Herdr が prompt を断った場合は、同じ本文を端末へ文字と Enter として入力し、`"via":"input"` を返します。エラーは `{"error":{"code":"...","message":"..."}}` です。相手が入れ替わった場合は `session_changed` です。CORS を開放せず、異なる Origin と cross-site fetch を拒否します。

## キーと文字

どちらも相手の状態（承認待ち・作業中・状態不明）を問わず端末へ届けます。宛先の確かめと Origin 検査は送信と同じです。成功応答は `{"status":"submitted"}`。

- `POST /api/keys`: `{"pane_id":"w1:p3","session_id":"一覧の識別子","keys":["down","enter"]}`。名前は Herdr が解釈します（`enter`・`esc`・`up`・`shift+tab`・`ctrl+c`・`alt+x`・`f1`・`y` など）。1回に32個まで、空白・制御文字を含む名前は拒否します。
- `POST /api/input`: `{"pane_id":"w1:p3","session_id":"一覧の識別子","text":"y","enter":false}`。`enter: false` は確定せずに打ち、`true` は文字のあとに Enter を押します。本文と同じ制限です。

## pane と agent の管理

いずれも送信と同じ Origin 検査を行います。

- `GET /api/kinds`: Herdr の agent の一覧（`server.agent_manifests`）を `{"kinds":[...]}` で返します。`agent.start` はこれ以外の名前（`omp` など）も受けます。
- `POST /api/panes`: `{"placement":{"kind":"workspace"},"cwd":"/abs/path","kind":"agy","args":[],"name":null}`。`placement` は `{"kind":"tab","workspace_id":"w1"}`、`{"kind":"split","pane_id":"w1:p2","direction":"right"}`（`down` も可）も受けます。`preset_id` を渡すと保存済みの起動プリセット（`kind`・`cwd`・`args`）を補完し、個別指定した項目で上書きできます。pane を作って `agent.start` を呼び、`{"pane_id":"w1:p3","started":true}` を返します。pane は作れて agent が起きなかった場合は `started: false` と Herdr の理由 `message` を返します（pane は残ります）。`name` が空なら `<種類>-<pane の番号>` です。
- `POST /api/panes/close`: `{"pane_id":"w1:p3","session_id":"一覧の識別子"}`。成功は `{"status":"closed"}`。
- `POST /api/workspaces/close`: `{"workspace_id":"w1","terminals":["一覧で見えていた terminal_id", ...]}`。今の pane の組と違えば `session_changed`（409）で閉じません。
- `POST /api/rename`: `{"kind":"agent","pane_id":...,"session_id":...,"name":"..."}`、`{"kind":"pane",...,"label":"..."}`（空で既定に戻す）、`{"kind":"tab","tab_id":"w1:t1","label":"..."}`、`{"kind":"workspace","workspace_id":"w1","label":"..."}`。成功は `{"status":"renamed"}`。名前は1行・64文字まで。

## 画像の一時保存

本文に画像ファイルそのものを載せる`Content-Type`（`image/png`、`image/jpeg`、`image/webp`）を指定します。
上限は1枚20 MiBです。内容の先頭がPNG・JPEG・WebPであることも確かめ、HEIC等は`unsupported_image`（415）、超過は`image_too_large`（413）で拒否します。
宛先は会話取得と同じく、指定のpaneが同じCLIセッションのままであることを確認します。送信と同じOrigin検査を適用します。
成功応答は`{"path":"/home/<user>/.cache/agent-talk/images/image-<random>.png"}`の絶対パスです。
サーバーが名前を生成し、既存ファイルを上書きしません。保存だけでは対象へ何も入力しません。
画像は保存から24時間後に自動削除されます。パスは本文に含めて`POST /api/messages`で渡します。

## 会話のページ取得

会話レスポンスの `older_cursor` は過去ページ（先頭なら `null`）、`next_cursor` はそのページの続きの取得に使います。`has_more` は要求方向に続きがあること、`pending_tail` は書きかけの末尾待ち、`truncated` は読み取れない記録の省略を表します。カーソルはその native 履歴専用です。ファイルの置換・縮小等で `cursor_changed`（409）になったら、表示中の会話を保持して直近を開き直します。native 履歴の通常の追記を前提とし、独立した会話の保存・再送は行いません。

## スニペット・起動プリセット・task-server 紐付け

設定はデータディレクトリ（既定 `$HOME/.local/share/agent-talk`）配下の `snippets.json`・`presets.json`・`bindings.json` に永続化します。書き込み系（`POST`・`PUT`・`DELETE`）は送信と同じ Origin 検査を行います。

- `GET/POST/PUT/DELETE /api/snippets`（`PUT`/`DELETE` は `/api/snippets/{id}` も可）: `title`・`body`・`category`・`order` を保存し、本文内の `{{repo}}`・`{{branch}}`・`{{task}}` 等の差し込み変数名を `variables` として返します。初回起動時に実用的な既定スニペットを作成します。
- `GET/POST/PUT/DELETE /api/presets`（`PUT`/`DELETE` は `/api/presets/{id}` も可）: `name`・`kind`・`args`・`cwd`・`label`・`order` を保存します。初回起動時に既定プリセットを作成し、`POST /api/panes` の `preset_id` から利用できます。
- `GET/PUT/DELETE /api/bindings`（`PUT`/`DELETE` は `/api/bindings/{target}` も可）: `pane_id` または pane / タブ名（`target`）に対して `project`・`tag` を紐付けます。紐付けがある pane には `GET /api/agents` の各要素に `tasks`（`target`・`project`・`tag`・`linked`・`ready_count`・`active_count`・`ready_tasks`）を付与します。
- `GET /api/tasks/summary`: 環境変数 `TASK_SERVER_URL`（Streamable HTTP MCP `/mcp`）が設定されている場合のみ `task-server` から `project` / `tag` 候補・各 `ready` 件数・タスク要約を返します。`?project=...&tag=...&ready_only=true` で絞り込めます。未設定や到達不可時も 500 にせず `configured` / `available` と空配列で `200 OK` を返します。
