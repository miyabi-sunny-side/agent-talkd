# agent-talk

Herdr内のagent（Codex、Claude Code、Antigravity CLIなど）をブラウザから俯瞰・操作するWebコックピットです。
指示は端末で打つのと同じくCLIへ届くため、PCとスマホの両方から同じセッションをそのまま継続できます。

PCなどの広画面では左サイドバー（ワークスペース別・優先順切替、状態フィルタ、`j`/`k`キー移動）と右詳細ペインの2ペインで運用できます。モバイルでは1行ヘッダ・ボトムシート切替・左右スワイプによる単一ペインで片手操作できます。

一覧は承認待ち（`blocked`）、サブエージェント稼働（`subagent_running`）、実行中（`working`）、完了（`done`）、待機（`idle`）の優先順で並び、Antigravity CLI（`agy`）の子サブエージェントの役割・ステップ・実行中ツール・経過時間も展開して確認できます。詳細では構造化会話ログとANSIカラー対応のリアルタイム生端末（既定`observe`、単一スロットで`control`切替、モバイル向け最小限Extra Keys付き）を行き来できます。

`{{repo}}`等の差し込み変数付きスニペット、引数付き起動プリセット、paneごとの`task-server`プロジェクト/タグ紐付けとready件数表示にも対応します。一覧行にpane終了ボタンは置かず、pane終了は詳細の`⋮`メニュー内の確認ダイアログへ隔離しています。承認待ちの即時操作は「OK (Enter)」と「画面を開く」の2択です。

## 必要な環境

agent-talkを動かすLinux x86_64またはmacOS arm64のマシンと、同じマシンで動く[Herdr](https://herdr.dev/docs/install/)、Herdrがagentとして認識するCLIが必要です。Herdrのsocketに接続でき、CLIの会話履歴を読めるユーザー権限で動かします。遠隔から閲覧する場合はTailscaleや認証付きプロキシなどの接続環境を用意してください。

**アプリにログイン機能はなく、HTTPは全IPv4インターフェースで待ち受けます。**
**画面からHerdr内の端末へキーと文字を送れます（Ctrl+Cや生端末のcontrol入力を含む）。**
起動前にファイアウォールやプロキシで利用者以外からの接続を制限してください。
Tailscaleやプロキシのアクセス設定は運用側で管理します。同じ権限のプロセスもAPIを利用できます。

## Herdrを準備する

1. [Herdrの導入手順](https://herdr.dev/docs/install/)に従ってインストールします。
2. Codex・Claude Code・Antigravity CLIはintegrationを入れると、返答やサブエージェント進捗を会話履歴から読めます。

   ```sh
   herdr integration install codex
   herdr integration install claude
   herdr integration install antigravity-cli
   herdr integration status
   ```

   integrationの無いCLIや履歴がまだ登録されていないセッションは、端末の出力から返答を読みます。
3. 作業ディレクトリで`herdr`を起動し、そのpane内でCLIを起動します。すでにHerdr内にいる場合は新たに起動する必要はありません。

詳しい初回操作は[Herdrの案内](https://herdr.dev/agent-guide.md)を参照してください。agent-talkはHerdrと同じユーザー・接続環境で動かします。

## agent-talkを起動する

[Releases](https://github.com/miyabi-sunny-side/agent-talkd/releases/latest)から、環境に合うarchiveと同名の`.sha256`ファイルを同じディレクトリへダウンロードしてください。

| 環境 | archive |
|---|---|
| Linux x86_64 | `agent-talk-linux-x86_64.tar.gz` |
| macOS arm64 | `agent-talk-macos-aarch64.tar.gz` |

Linuxでの確認・展開・起動例です。

```sh
sha256sum -c agent-talk-linux-x86_64.tar.gz.sha256
tar -xzf agent-talk-linux-x86_64.tar.gz
./agent-talk --version
PORT=5002 ./agent-talk daemon
```

macOSでは`shasum -a 256 -c`で確認し、archive名をmacOS用へ置き換えます。archiveには`agent-talk`と`LICENSE`が入り、ブラウザ画面はバイナリに含まれています。同じPCでは<http://localhost:5002>、遠隔では用意したTailscaleやプロキシのURLを開いてください。終了したいときはdaemonを起動した端末でCtrl+Cを押します。

## 基本操作

一覧でpaneの状態・1行プレビュー・サブエージェント稼働（`Sub×N`）・`task-server`の`ready`件数を確認し、対象のpaneを開きます。詳細ペイン下部のコンポーザーから本文を入力するか、スニペットを選んで変数を差し込み、「送信」を押してください。画像（PNG・JPEG・WebP、20 MiBまで）を添付すると一時保存先の絶対パスが本文へ入り、24時間後に自動削除されます。

詳細ヘッダの「会話」と「端末」を切り替えると、構造化ログとリアルタイム生端末（`observe` ⇄ `control`）を行き来できます。新しいagentはヘッダの「＋ 起動」からプリセットまたはカスタム指定で起動でき、paneの名前変更・`task-server`紐付け・確認付きpane終了は詳細ヘッダの`⋮`メニューにまとめています。

承認待ちのagentへの送信ではHerdrのpromptの代わりに端末へ文字とEnterとして入力されます。送信中に接続が切れた場合は会話を確認してから再送してください（自動再送は行いません）。履歴の取得条件や環境変数は[設定と移行](docs/operations.md)を参照してください。

## 設定・更新

環境変数は待受ポート`PORT`（既定`5002`）、ログレベル`LOG_LEVEL`（既定`info`）、接続先Herdrのsocketを指定する`HERDR_SOCKET_PATH`または`HERDR_SESSION`（未指定時は既定セッション）、任意の`task-server`連携用`TASK_SERVER_URL`（Streamable HTTP MCP URL、例: `http://127.0.0.1:5005/mcp`）を使います。独自クライアント向けの[HTTP API](docs/api.md)もあります。

`./agent-talk update`は配布物のchecksumを確認して実行ファイルを更新します。更新後はdaemon（常駐時はサービス）を再起動してください。

## ソースからのビルド

Rust 1.96 / Node 24 / npmを使います。ソースを取得してフロントから順にビルドします。

```sh
git clone https://github.com/miyabi-sunny-side/agent-talkd.git
cd agent-talkd
npm --prefix client ci
npm --prefix client run build
cargo build --locked --release
```

生成物は`target/release/agent-talk`です。フロントをビルドしない場合、UIは503を返します。検証コマンドは[AGENTS.md](AGENTS.md)、UIの意匠規則は[DESIGN.md](DESIGN.md)、内部の構成は[docs/design.md](docs/design.md)を参照してください。
