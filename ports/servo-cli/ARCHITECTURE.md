# servo-cli 定義書（C4 モデル）

servo-cli は、Servo でページ（SPA を含む）を開き、描画し終えた本文をテキストで
標準出力に出す CLI である。curl では読めない、JavaScript で中身を作るページを、
AI エージェントやシェルから読めるようにする。

この文書は C4 モデルの4つの段階で構成を定義する。

| 段階 | 見るもの | 節 |
|---|---|---|
| 1. コンテキスト | servo-cli と、使う人・外のシステムの関係 | [1](#1-コンテキスト図) |
| 2. コンテナ | servo-cli のプロセスの中で動く大きな部品（スレッド） | [2](#2-コンテナ図) |
| 3. コンポーネント | servo-cli 本体と、エンジンに足した部品 | [3](#3-コンポーネント図) |
| 4. コード | 1回の実行の流れと、主な型・関数 | [4](#4-コード実行の流れ) |

外部とのやり取り（入力、出力、終了コード、報告の JSON）の定義は [5](#5-インターフェース定義) にまとめる。
判定の仕組みの設計と理由は [DESIGN.md](DESIGN.md) にある。

---

## 1. コンテキスト図

```mermaid
C4Context
  title servo-cli のコンテキスト

  Person(user, "利用者", "自分のブラウザでサインインし、状態を書き出す")
  System_Ext(agent, "AI エージェント / シェル", "servo-cli を実行し、標準出力の本文を読む。サイトごとの絞り込みはシェルで行う")
  System(cli, "servo-cli", "ページを開き、読み終わった時点の本文と報告を出す")
  System_Ext(site, "対象のウェブサイト", "HTML、JavaScript、API を返す。SPA を含む")
  System_Ext(browser, "利用者のブラウザ", "サインイン済みの状態（クッキー、localStorage）を書き出す")

  Rel(user, browser, "サインインする")
  Rel(browser, cli, "クッキーファイル、localStorage ファイル", "Netscape 形式 / JSON")
  Rel(agent, cli, "実行する", "コマンドライン")
  Rel(cli, site, "ページとデータを取得する", "HTTPS")
  Rel(cli, agent, "本文（標準出力）、報告（標準エラー）、終了コード")
```

- servo-cli はサインインの画面を操作しない。サインインは利用者が自分のブラウザで行い、
  その結果だけを渡す。
- ボット検知を避ける機能は持たない。
- 出力は加工しない。Markdown への変換や絞り込みは、使う側（シェル、AI）の仕事とする。

## 2. コンテナ図

servo-cli は **1つのプロセス** で動く。C4 の「コンテナ」は、ここではプロセスの中の
主なスレッドと、エンジン全体で共有する表にあたる。

```mermaid
C4Container
  title servo-cli のコンテナ（1プロセス）

  System_Ext(site, "対象のウェブサイト")
  Container_Ext(files, "サインイン状態のファイル", "ファイル", "クッキー、localStorage")

  Container_Boundary(proc, "servo-cli プロセス") {
    Container(main, "servo-cli 本体", "Rust、メインスレッド", "引数を読み、状態を入れ、読み終わりを判定し、出力する")
    Container(constellation, "コンストレーション", "Rust、libservo", "ページとスレッドのまとめ役。読み込みの指示を配る")
    Container(script, "スクリプトスレッド", "Rust + SpiderMonkey", "HTML の解析、DOM、JavaScript、タイマー、スタイル、レイアウト")
    Container(net, "ネットワークスレッド", "Rust", "HTTP 通信、クッキー置き場")
    Container(storage, "ストレージスレッド", "Rust", "localStorage、IndexedDB")
    Container(paint, "描画", "Rust、ソフトウェア描画", "1280×800 の画面に描く")
    ContainerDb(vt, "仮想時間の表", "servo_base::virtual_time", "ページの時計、スレッドごとの待ち状態、通信中の要求、問題の記録")
  }

  Rel(files, main, "読み込む")
  Rel(main, net, "クッキーを入れる", "SiteDataManager")
  Rel(main, storage, "localStorage を入れる", "SiteDataManager")
  Rel(main, constellation, "ページを開く、JS を評価する", "WebView")
  Rel(constellation, script, "読み込み、イベント")
  Rel(script, net, "取得")
  Rel(net, site, "HTTPS")
  Rel(script, storage, "読み書き")
  Rel(script, paint, "表示リスト")
  Rel(script, vt, "待ち状態、時計の読み取り、要求の開始と終了")
  Rel(main, vt, "待ち状態を見る、時計を進める")
```

- **仮想時間の表** はプロセス全体で1つ。時計を進められるのは servo-cli 本体だけ。
- 仮想時間が効くのはスクリプトスレッド（ページを動かすスレッド）だけ。ワーカー、
  ネットワーク、描画は実時間のまま。クッキーの期限と TLS も実時間で判定する。
- プロセス内で時計を共有するので、マルチプロセスモードでは使わない。

## 3. コンポーネント図

### 3.1 servo-cli 本体（`ports/servo-cli`）

```mermaid
C4Component
  title servo-cli 本体のコンポーネント

  Container_Ext(engine, "libservo（エンジン）")
  ContainerDb_Ext(vt, "仮想時間の表")

  Container_Boundary(cli, "servo-cli 本体") {
    Component(options, "引数の解析", "main.rs: parse_options", "URL、予算、上限、ファイル、出力の選択")
    Component(auth, "サインイン状態", "auth.rs", "クッキーファイルと localStorage ファイルの解析")
    Component(login, "サインインページの判定", "login.rs", "URL を単語に分け、ホスト名とパスの区切りごとに判定する")
    Component(redact, "URL の秘密の除去", "redact.rs", "報告に出す文字列から、URL のクエリとフラグメントを除く")
    Component(loop, "読み終わりの判定", "main.rs: main のループ", "待ち状態を見て、時計を進めるか、終わるかを決める")
    Component(watch, "本文の見張り", "main.rs: TextWatch", "本文を取り直し、最後に変わった時刻を覚える")
    Component(hidden, "隠れた部分の抽出", "hidden.js", "display: none などの要素の文字を、要素の説明付きで集める")
    Component(report, "報告と終了コード", "main.rs", "標準エラーの報告、servo-cli-report の JSON、終了コード")
  }

  Rel(options, auth, "ファイルのパス")
  Rel(auth, engine, "クッキー、localStorage を入れる")
  Rel(loop, vt, "observe() / advance_to()")
  Rel(loop, watch, "本文を取る時機")
  Rel(watch, engine, "innerText を評価")
  Rel(hidden, engine, "評価（--hidden のとき）")
  Rel(loop, report, "終わり方")
  Rel(login, report, "サインインが必要か")
  Rel(report, redact, "出力する前に通す")
```

| コンポーネント | 責任 | 主な場所 |
|---|---|---|
| 引数の解析 | 引数を `Options` にする。誤りは終了コード 2 | `main.rs` `parse_options` |
| サインイン状態 | ファイルを読む。値は表示もログもしない | `auth.rs` |
| サインインページの判定 | 最後の URL がサインインページかを判定する | `login.rs` |
| URL の秘密の除去 | 報告に出す URL から、クエリとフラグメントを除く | `redact.rs` |
| 読み終わりの判定 | 完了、安定、変化中、時間切れを決める。時計を次のタイマーまで進める。完了は、本文を読んだ後の2回目の確認で確かめる | `main.rs` `main` |
| 本文の見張り | 本文が最後に変わった時刻（ページの時間）を覚え、安定を判定する | `main.rs` `TextWatch` |
| 隠れた部分の抽出 | `--hidden` の出力を作る | `hidden.js` |
| 報告と終了コード | 人が読む報告、JSON、終了コード | `main.rs` |

### 3.2 エンジンに足した部品

エンジンへの変更は既定で働かない。servo-cli が有効にしたときだけ働く。

```mermaid
C4Component
  title エンジンに足した部品

  Container_Boundary(engine, "libservo（フォーク）") {
    ComponentDb(vt, "virtual_time", "components/shared/base/virtual_time.rs", "時計、スレッドの表、要求の表、問題の記録、observe（状態と要求を1回で読む）")
    Component(clock, "時計の差し替え", "cross_process_instant.rs、timers、script_runtime.rs", "performance.now、Date、setTimeout を仮想時計に向ける")
    Component(wait, "待ち状態の報告", "messaging.rs、script_thread.rs、timers.rs", "眠る前に状態（一番早い1回きりのタイマーを含む）を書き、起きたら書き直す")
    Component(fetch, "通信の記録", "fetch.rs、network_listener.rs", "要求の開始、終了、失敗")
    Component(dom, "DOM の記録", "eventsource、websocket、worker、script 要素、IndexedDB", "流しっぱなしの接続、使った機能、読めなかったスクリプト、未完了の処理")
    Component(site, "状態の書き込み口", "site_data_manager.rs、storage/lib.rs", "localStorage に1件書く。Cookie 型を公開する")
  }

  Rel(clock, vt, "時刻を読む")
  Rel(wait, vt, "thread_sleeping / thread_woke")
  Rel(fetch, vt, "request_started / request_finished / request_failed")
  Rel(dom, vt, "note_use / note_problem / async_operation_*")
```

## 4. コード（実行の流れ）

```mermaid
sequenceDiagram
  autonumber
  participant A as 呼び出し側
  participant M as servo-cli 本体
  participant V as 仮想時間の表
  participant E as エンジン
  participant S as サイト

  A->>M: servo-cli URL [オプション]
  M->>M: 引数とファイルを読む（誤りは終了コード 2）
  M->>V: enable_virtual_time()（--no-virtual-time なら監視だけ）
  M->>E: 空のページを開く
  M->>E: クッキー、localStorage を入れる
  M->>E: URL を読み込む
  E->>S: HTML、JS、API
  M->>M: load を待つ（来なければ 8 秒で見切る）
  loop 読み終わるまで
    M->>V: observe()（待ち状態と通信の表を1回で）
    alt 待ち状態で、予定がない
      M->>E: innerText を取る
      M->>V: observe()（増えたのが読み取りの分だけか）
      M->>M: そうなら完了、違えば見直す
    else 待ち状態で、予算内に1回きりのタイマーがある
      M->>V: advance_to(次のタイマー)
    else 待ち状態で、定期処理だけ
      M->>E: innerText を取る（本文の見張り。2 秒変わらなければ安定）
      M->>V: advance_to(次のタイマー)
    else 動いている
      M->>M: 少し待つ（実時間）
    end
  end
  M->>E: innerText（--hidden なら hidden.js も）
  M->>M: サインインページかを判定
  M-->>A: 標準出力: 本文（サインインページなら何も出さない）
  M-->>A: 標準エラー: 報告と servo-cli-report JSON（URL のクエリとフラグメントは除く）
  M-->>A: 終了コード
```

時計を進める規則（予算、1回きりのタイマーと定期処理の区別、安定の待ち時間 2 秒、
通信と load の見切り 8 秒、同じ URL への要求 50 回での打ち切り、強制前進）は
[DESIGN.md](DESIGN.md) の 5 節、完了の確かめ方は 6 節にある。

## 5. インターフェース定義

### 5.1 入力

```
servo-cli <url> [--wait <selector>] [--timeout <secs>] [--budget <secs>]
                [--no-virtual-time] [--hidden]
                [--cookies <file>] [--local-storage <file>] [--login-pattern <text>]...
```

| オプション | 意味 | 既定 |
|---|---|---|
| `--timeout <秒>` | 実時間の上限 | 30 |
| `--budget <秒>` | ページの時間（仮想時間）の予算 | 10 |
| `--wait <セレクタ>` | 読み終わりに加えて、この要素が現れるのを待つ | なし |
| `--no-virtual-time` | 仮想時間を使わず、実時間で動かす | 仮想時間を使う |
| `--hidden` | 見えている本文の後に、表示されていない部分の文字も出す | 出さない |
| `--cookies <ファイル>` | Netscape 形式のクッキーファイル | なし |
| `--local-storage <ファイル>` | `{"<オリジン>": {"<キー>": "<値>"}}` の JSON | なし |
| `--login-pattern <文字列>` | 最後の URL にこれを含めばサインインページとみなす（複数可） | なし |

### 5.2 出力

- **標準出力**: `document.body.innerText`。サインインが必要（終了コード 7）の
  ときは何も出さない。`--hidden` のときは続けて
  `--- hidden content (on the page but not shown) ---` の行と、隠れた部分ごとの
  `[番号] 要素の説明` と文字。
- **標準エラー**: `servo-cli:` で始まる、人が読む報告。最後の1行は
  `servo-cli-report {JSON}`。

### 5.3 終了コード

| コード | 意味 | 優先 |
|---|---|---|
| 0 | 完了、または安定で、問題なし | |
| 1 | 本文を取れなかった | |
| 2 | 使い方の誤り、ファイルを読めない | |
| 3 | `--wait` の要素が現れなかった | |
| 4 | 変化中のまま予算に達した | |
| 5 | 実時間の上限に達した | |
| 6 | 問題あり（失敗した通信、未処理の例外、読めなかったスクリプト） | 4、5 より上 |
| 7 | サインインが必要（サインインページで終わった）。標準出力は空 | 最優先 |

### 5.4 報告の JSON（`servo-cli-report`）

| 項目 | 型 | 意味 |
|---|---|---|
| `end` | 文字列 | `complete`、`stable`、`changing`、`timeout` |
| `ok` | 真偽 | 問題がなかったか |
| `login_required` | 真偽 | サインインページで終わったか |
| `last_url` | 文字列 | 最後の URL（クエリとフラグメントは除く） |
| `deterministic` | 真偽 | 決定論の保証があるか（仮想時間、打ち切りなし、強制前進なし、ワーカー等なし、時間切れでない） |
| `virtual_time` | 真偽 | 仮想時間を使ったか |
| `page_ms` / `real_ms` | 数 | ページの時間 / 実時間 |
| `pending` | オブジェクト | 残っていたもの: `requests`、`streams`、`timers`、`animation_frames`、`async_operations` |
| `lingering` | 配列 | 待つのをやめた通信 |
| `problems` | 配列 | `{kind, detail}`。kind は `request-failed`、`script-failed`、`exception` |
| `uses` | 配列 | 使っていた機能（`worker`、`sse`、`websocket`） |
| `notes` | 配列 | その他のメモ（load が来なかった、同じ URL への要求の打ち切り など） |

報告に出す URL は、すべてクエリとフラグメントを除く（例外メッセージの中の URL も）。

### 5.5 守ること

- クッキー、トークン、localStorage の値は、表示もログもディスクへの保存もしない。
  報告には件数だけを書く。URL のクエリとフラグメントも報告に出さない。
- 決定論の主張は「サーバーの応答の内容と到着順が同じなら、読む時点と出力は同じ」に限る。
- 既知の穴（Math.random が固定されない、フォントや画像のデコードを待たない など）は
  [DESIGN.md](DESIGN.md) の 12 節にある。
