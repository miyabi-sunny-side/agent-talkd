# agent-talk

Herdr内のagent（Codex、Claude Code、Antigravity CLIなど）へブラウザから指示を送り、返答を読むアプリです。
指示は端末で打つのと同じくCLIへ届くため、後で端末から作業を続けられます。

## 必要な環境

- agent-talkを動かすLinux x86_64またはmacOS arm64のマシン
- 同じマシンで動く[Herdr](https://herdr.dev/docs/install/)と、Herdrがagentとして認識するCLI
- Herdrのsocketに接続でき、CLIの会話履歴を読めるユーザー権限
- 閲覧用ブラウザ。遠隔利用にはTailscaleや認証付きプロキシなどの接続環境

**アプリにログイン機能はなく、HTTPは全IPv4インターフェースで待ち受けます。**
**画面からは、Herdr内の端末へキーと文字を送れます（Ctrl-Cや任意のキー名を含む）。**
起動前に、ファイアウォールやプロキシで利用者以外からの接続を制限してください。
Tailscaleやプロキシのアクセス設定は運用側で管理します。同じ権限のプロセスもAPIを利用できます。

## Herdrを準備する

1. [Herdrの導入手順](https://herdr.dev/docs/install/)に従ってインストールします。
2. CodexとClaude Codeは、integrationを入れると返答をCLIの会話履歴から読めます。

   ```sh
   herdr integration install codex
   herdr integration install claude
   herdr integration status
   ```

   integrationの無いCLIや、履歴がまだ登録されていないセッションは、端末の出力から返答を読みます。
3. 作業ディレクトリで`herdr`を起動し、そのpane内でCLIを起動します。
   すでにHerdr内にいる場合は、新たにHerdrを起動する必要はありません。

詳しい初回操作は[Herdrの案内](https://herdr.dev/agent-guide.md)を参照してください。
agent-talkは、Herdrと同じユーザー・接続環境で動かします。

## agent-talkを起動する

[Releases](https://github.com/miyabi-sunny-side/agent-talkd/releases/latest)から、
環境に合うarchiveと同名の`.sha256`ファイルを同じディレクトリへダウンロードします。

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

macOSでは`shasum -a 256 -c`で確認し、archive名をmacOS用へ置き換えます。
archiveには`agent-talk`と`LICENSE`が入り、ブラウザ画面はバイナリに含まれています。
同じPCでは<http://localhost:5002>、遠隔では用意したTailscaleやプロキシのURLを開きます。
終了する場合は、daemonを起動した端末でCtrl+Cを押してください。

## 最初のメッセージを送る

1. 一覧の作業先・CLI・状態を確認し、送信するセッションを開きます。一覧にはagentの居ないpane（shellなど）も並びます。
2. 「手紙」を開き、本文を入力して「送信」を押します。
3. 「会話」で返答を確認します。送信受付の表示は、CLIの作業完了を意味しません。

「会話」はCLIの保存済み履歴（Codex・Claude Codeで履歴の所在がHerdrに報告されている場合）か、
Herdrが保持する端末の出力です。端末の出力は「前の出力」で遡れます。「画面」はHerdrの現在の表示（色つき）です。
タブを切り替えても宛先と下書きは保たれます。
「画面」の下のキー（Enter・Esc・矢印・Tab・y / nや数字など）で、承認の問いや選択肢に答えられます。
欄に文字を書いて「打つ」「打って Enter」、`ctrl+x`や`f1`などの名前を書いて「キーとして押す」もできます。
「画像を追加」でスクリーンショットや写真（PNG・JPEG・WebP、20 MiBまで）を選ぶと、保存先のパスが本文に入ります。
説明を書き足して「送信」すると、CLIがそのパスから画像を読めます。画像は24時間後に自動で削除されます。
長い履歴は「古い会話」「新しい会話」で辿り、「最新へ戻る」で直近へ戻れます。

## paneとagentを管理する

一覧の「新しい agent を起こす」（またはメニューの「新しい agent」）で、CLIの種類・作業ディレクトリ・置き場所
（新しいworkspace、workspaceの新しいタブ、開いているpaneの右・下に分割）を選んでagentを起こせます。
起動直後の問いには「画面」のキーで答えます。
メニューの「この pane の名前・閉じる」でpane（agent）の名前を変え、paneを閉じられます。
一覧の各workspaceの「管理」で、workspaceとタブの名前を変え、workspaceを閉じられます。
閉じたpaneの処理は終わり、元に戻せません。

承認待ちのagentへの手紙は、Herdrのpromptの代わりに、端末へ文字とEnterとして入力します。
送信中に接続が切れた場合は、会話を確認してから再送してください。自動再送はありません。
履歴の取得条件や表示上限は[設定と移行](docs/operations.md#対応とセッションの接続)にあります。

## 設定・更新

待受ポートは`PORT`（既定`5002`）、ログのレベルは`LOG_LEVEL`（既定`info`）で指定します。
Herdrのsocketは、Herdrと同じく`HERDR_SOCKET_PATH`、`HERDR_SESSION`、既定のセッションの順に選びます。
履歴の保存先、旧brokerからの移行は[設定と移行](docs/operations.md)を参照してください。
独自クライアント向けの[HTTP API](docs/api.md)もあります。

`./agent-talk update`は配布物のchecksumを確認して実行ファイルを更新します。
更新後はdaemonを再起動してください。サービスとして常駐させた場合は、そのサービスを再起動します。

## 開発

Rust 1.96 / Node 24 / npmを使います。ソースを取得してフロントから順にビルドします。

```sh
git clone https://github.com/miyabi-sunny-side/agent-talkd.git
cd agent-talkd
npm --prefix client ci
npm --prefix client run build
cargo build --locked --release
```

生成物は`target/release/agent-talk`です。フロントをビルドしない場合、UIは503を返します。
検証コマンドは[AGENTS.md](AGENTS.md)、UIの設計は[DESIGN.md](DESIGN.md)、
内部の構成は[docs/design.md](docs/design.md)を参照してください。
