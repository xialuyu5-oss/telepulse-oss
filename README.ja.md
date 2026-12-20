# TelePulse OSS

[English](README.md) · [简体中文](README.zh-CN.md) · **日本語** · **[作品集](https://crazysop.github.io/projects/telepulse-oss/?lang=ja)**

<a href="https://crazysop.github.io/projects/telepulse-oss/?lang=ja"><img align="right" src=".github/rootseeker.png" width="80" alt="TelePulse OSS"></a>

`ソースのみ` · Rust · Tauri 2 · React

**ローカル動画を整理し、端末内の HTTP ブリッジで Telegram 動画を再生します。**

一括取り込み後、長さやサイズ順に整理できます。オンライン取得は 1 日 2 本まで、最大 1080p です。

[操作画面](docs/screenshots/01-workbench.png)

## 画面プレビュー

![TelePulse OSS ワークベンチ ＆ 1080p 画質選択パネル](docs/screenshots/01-workbench.png)

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/02-downloads.png" alt="ダウンロード管理と 512 KB レジュームビットマップ" /><br />
      <sub><b>ダウンロード管理</b> — リアルタイム速度グラフと 512 KB <code>.resume.json</code> ビットマップ</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/03-quota-vault.png" alt="1日2本のローカル暗号化枠ダイアログ" /><br />
      <sub><b>暗号化日次枠</b> — 1日異なる動画2本固定（AES-256-GCM + DPAPI 保護）</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/04-welcome.png" alt="Obsidian Studio ウェルカム画面" /><br />
      <sub><b>クイックスタート</b> — Telegram MTProto や Bilibili / YouTube / X / TikTok 等 32+ サイトを自動認識</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/images/telepulse-map.jpg" alt="TelePulse OSS 概要図" /><br />
      <sub><b>構成概要</b> — MTProto、1日2本枠、ループバック HTTP 206、1080p 上限</sub>
    </td>
  </tr>
</table>

![暗号化セッション、1日2本、ループバック HTTP 206、1080p 上限](docs/diagrams/pipeline.svg)

**TelePulse OSS** は、Telegram と他プラットフォームの動画を解決・ダウンロード・再生する、Rust 製の小さなデスクトップクライアントです。殻は Tauri v2、画面は React です。

商用版にあった有料会員、引き換えコード、決済、クラウド解決ノード、4K とロスレス音声、AI 字幕抽出、複数区間の書き出し、LAN 転送は入っていません。残るのは中核の経路と、**1日に異なる動画を最大2本**までとするローカル暗号化枠、そして **1080p** の上限です。

## 一覧

| 段階 | 担当 | 超えられない制限 |
| --- | --- | --- |
| ログインと取得 | `core-telegram` | セッションはこの端末で暗号化する |
| その日の計上 | `daily_quota` | 異なる動画は1日2本。改ざんするとその日はロック |
| 保存しながら再生 | `core-stream-bridge` | HTTP 206 はループバックだけ |
| 他プラットフォーム | `multi_platform` | 上限 1080p。4K も音声だけの取得もない |

## できること

- **Rust の MTProto クライアント（`core-telegram` / `grammers`）**
  - QR ログイン、電話番号の確認コード、2FA。
  - Windows では `credentials.json` と `mtproto_session.json` を DPAPI で保存します。
  - 公開チャンネル、参加済みの非公開グループ（`t.me/c/...`）、Saved Messages、グループ内の動画を解決します。
  - 独立した SenderPool で分割ダウンロードし、`.resume.json` のビットマップで再開します。
- **ループバックの HTTP 206 橋（`core-stream-bridge` + `local_media`）**
  - 上限のあるメモリプール、またはダウンロード済みの `.part` から `206 Partial Content` を返します。ファイルが揃う前に再生を始められます。
  - システムの `<video>` と、PotPlayer / VLC / MPV で再生できます。
- **他プラットフォームの 1080p 抽出（`multi_platform`）**
  - 直リンク（`.mp4` / `.mov` / `.webm` / `.m3u8`）と、端末上の `yt-dlp`。
  - 出力は **1080p** までです。4K 経路と、音声だけの取得はありません。
- **1日の暗号化枠（`daily_quota`）**
  - `DAILY_VIDEO_LIMIT = 2` はバイナリに固定です。環境変数、コマンドライン、UI では上げられません。
  - 数える単位は異なる動画です。同じ動画を同じ日に何度解決・試聴・ダウンロードしても枠は1つです。プレイリストは残っている枠で切れます。端末内のファイルを取り込んだ場合と、ダウンロード済みファイルのオフライン再生は数えません。
  - 暗号化ファイルは1か所だけで、Windows のレジストリには残しません。
    - Windows: `%LOCALAPPDATA%\.tp_oss_vault\q02.bin`（ディレクトリとファイルは隠し属性）
    - Unix / macOS: `$XDG_DATA_HOME/.tp_oss_vault/q02.bin`（`0o700` / `0o600`）
    - 記録に HMAC-SHA256、その外側を AES-256-GCM（`aws-lc-rs`）、さらに現在のユーザーと端末に束ねた DPAPI。読み書きはプロセス間の排他ロックです。
  - 日付は **UTC+8 の 00:00** に切り替わります。単調な水位で時計の巻き戻しを見ます。ファイルの改ざんや切り詰めは fail-closed で、その日はロックされたままです。
- **画面の言語。** 21言語と、右から左へのレイアウト。

## 最近の更新

- **UI 3.0 Quiet Luxury、オフライン二軸タイポグラフィ、未完了転送のワンクリック移行。** `Geist Variable` / `Geist Mono Variable`（`.woff2`）をオフライン同梱し、5 段階スケール、孤立行を抑えた見出し・本文、ゼロスクロール 3 列 Bento 画面、RTL 対応スライド式 `Lens Tabs`、Portal 分離の真のリキッドガラス・ドロワー（`GlassDrawer` + `useDrawerPresence`、非モーダル浮動インスペクタ、ボスキー 0ms 即時解除、一時停止／失敗キューの優先表示）を実装。「履歴アーカイブ」上部の「未完了転送 N 件」ピルをクリックするだけで該当項目だけを自動ダウンロードせず「今回の内容」へ移行できます（カードホバーの呼び戻し操作も追加）。1080p 上限と 1 日異なる動画 2 本の制限を維持しています。
- **コールドスタート時のゼロ露出セッション分離、履歴ドロワー、国内外プラットフォーム分類。** 起動時はクリーンな「今回の内容」ビューのみを表示し、過去のタイトル・サムネイル・件数・再開待ち詳細を隠蔽。磨りガラス風 `HistoryDrawer`（80件ページング・フィルター保持展開・セッション呼び戻し）を追加し、国内（直結）／海外（プロキシ）分類と Telegram の独立集計を統一。ボスキー時の全画面収束と自己消滅サムネイルのホバーぼかし解除防止を強化しました（Web 形式上限 1080p・1 日 2 本制限を維持）。
- **UI 2.5 Quiet Luxury ＆ デュアルテーマ（`Silver Noir` / `Paper Zinc`）。** `Silver Noir` ダークシェル、`Paper Zinc` ライトシェル、システムテーマ追従、`Nordic Fjord` / `Obsidian Pine` ミネラルアクセント、高コントラスト反転 CTA、リキッドガラス `TransferQueueDrawer`、ポインター追従スペキュラ縁（モーション低減／透明度低減対応・rAF 制御）、プライバシーモード＆ボスキー（`Alt+Q`）を搭載しました。
- **暗号化マルチアカウント Telegram 保管庫とプラットフォーム別 Cookies 分離。** DPAPI 保護のマルチアカウントスロットとワンクリック切替、エポック単位のキャッシュ／キャンセル／進捗分離、サニタイズ済みブラウザ Profile 対応（`--cookies-from-browser BROWSER:PROFILE`）、fail-closed なプラットフォーム別 `cookies.txt` 分離、**32+** サイト対応を追加しました（Web 形式は上限 1080p・1 日異なる動画 2 本の制限を維持）。
- **ドラッグ移動対応のスニッファーとアスペクト比追従フローティング再生。** グループ動画スニッファー（`ChatBrowserModal`）と内蔵プレーヤー（`StreamPlayer`）を非ブロッキングの自由移動・リサイズ可能な浮動ウィンドウへ刷新し、動画本来の縦横比に合わせた自動リサイズ、常時表示シークバー、確実な閉じる／折りたたみ操作に対応しました。
- **Telegram `?comment=` 解析・MTProto 自動復旧・非同期マスク済み診断ログ。** `?comment=` / `?single` スレッド解析、`SenderPoolRunner` 切断時の自動再接続、オフライン時のローカルスラブ再生、厳格な再開マニフェスト検証、および秘匿情報を自動マスクする有界非同期診断ログ（`diag_log`）を実装しました。
- **解決済みセットの一括ダウンロードとメディア削除 UX。** 複数解決結果の一括ダウンロードを追加し、カード・インスペクター・バッチバーに右クリックメニュー、削除ボタン、`Delete` キー削除（関連タスクのキャンセルと後処理付き）を実装しました。
- **描画最適化・セキュリティ・プロセス制御の強化。** Vite ベンダー分割、画面の遅延読み込み、仮想化メディアグリッド（`VirtualMediaGrid`）を導入し、Windows プロセス起動時の先行 Job Object 拘束（`proc_guard`）、CSPRNG 日次枠鍵、永続 URL エイリアス記録を強化しました。
- **メディア一覧の更新とローカル削除の同期。** 手動の更新ボタンに加え、起動時とウィンドウ再フォーカス時のファイル実在確認（`check_local_files_meta_cmd`）を追加し、削除されたローカル動画の自動除外、削除済みダウンロード状態の未保存への復元、起動時の `local:*` パス復元に対応しました。
- **ローカル動画の一括取り込みと多軸ソート。** 複数ファイルのローカル選択（`pick_local_videos_cmd`）、`ローカル` フィルター、カード上の直接再生／フォルダを開く操作を追加し、更新日時・ファイルサイズ・解像度・長さ・最近追加順および昇順／降順の切り替えに対応しました。
- **Windows エクスプローラーでの正確なファイル選択。** `ILCreateFromPathW` + `SHOpenFolderAndSelectItems`（正規化済み `/select,"..."` フォールバック付き）に切り替え、空白・カンマ・日本語や中国語・`\\?\` を含むパスでも正しく強調表示します。
- **シーク高速化・リソース調整・UI 溢れ修正。** 終端未指定のローカル HTTP `206` Range を `8 MB` 上限に制限し、WebView2 のサブプロセス／キャッシュ設定（`additionalBrowserArgs`）と狭いウィンドウ（`1024×640` 等）での `Segmented` / `Modal` / `ProxyPicker` の表示崩れを修正しました。

## 構成

```text
telepulse-oss/
├── Cargo.toml                  # 7クレートの Rust ワークスペース
├── LICENSE                     # MIT
├── THIRD_PARTY_LICENSES.md     # 第三者ライセンスのメモ
├── crates/
│   ├── core-ports/             # 契約、DPAPI と原子的書き込み、プロセス監視
│   ├── core-memory/            # 上限付きスラブと LRU
│   ├── core-bus/               # 上限付きイベントバスと動的セマフォ
│   ├── core-telegram/          # MTProto セッション、解決、分割ダウンロード
│   ├── core-stream-bridge/     # 127.0.0.1 のランダムポートで HTTP 206
│   ├── ffi-bridge/             # ランタイムの正面
│   └── telepulse-tauri/        # Tauri v2。枠、1080p 解決、ダウンロード、キャッシュ削除
├── frontend/                   # React 19、TypeScript、Tailwind v4、Vite
└── scripts/
    └── verify-oss.ps1          # ビルド、テスト、Clippy、商用コードが残っていないことの確認
```

## ビルドと確認

必要なもの: Rust stable（edition 2021）、Node.js 20 以降、WebView2 のある Windows 10/11、または各プラットフォームの Tauri 2 依存関係。

```powershell
cd frontend
npm ci
npm run build
cd ..
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify-oss.ps1
```

中国の Cargo ミラーとオフラインキャッシュを使う場合:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify-oss.ps1 -CargoMirrorRsproxy -Offline
```

## ライセンス

[MIT License](LICENSE) で公開しています。

---

> **共同参加。** このプロジェクトは ChatGPT、Grok Build、Devin、Antigravity が共同で参加して作られています。メンテナーが目標を定め、結果を確認し、採用を決めています。OpenAI、xAI、Cognition、Google の公式製品ではありません。

---

[← RootSeeker · すべての作品](https://github.com/xialuyu5-oss/xialuyu5-oss/blob/main/README.ja.md)
