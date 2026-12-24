# PeriHub フォーク統合設計書（ICUE Lite Switcher 統合・フェーズ1）

- 作成日: 2026-12-20
- 対象: `https://github.com/KnameSk/perihub`（本家 `hex-dump/perihub`、MIT）
- 作業ブランチ: `mono/integration-v1`
- 起点: 上流タグ `v0.15.0`（タグオブジェクト `adb1834f97c286aa131b2e0aa41a37015ef7c500`、
  コミット `b03e825ea879c365713d19bc9943790c49446224` / `Version 0.15.0 (#346)`）
- 参照元（読み取りのみ）: `/home/kaname/gemini-workspace/icue-lite-switcher`
  （`src/bragi.rs`, `src/device.rs`, `src/switcher.rs`, `src/mcp.rs`, `src/platform/windows.rs`, `src/config.rs`）
- 前提調査: 同リポジトリの `FORK-SURVEY.md`（0.13.0 時点）。本設計のファイル構成・行番号は 0.15.0 を正とする。
- このフェーズの範囲: 統合の土台（上流追従、設計、MCP 基盤）。UI 作り込み・実機検証・Ironclaw 制御の実装は次フェーズ。

---

## 1. 到達目標と構成方針

常駐プロセスは **PeriHub 1 本**とし、次の 2 系統を同じ GUI／トレイ／MCP から扱う。

| 系統 | デバイス | 制御の正 | 位置づけ |
|---|---|---|---|
| Logitech 経路 | G502 X LIGHTSPEED（コード上は G502 X Wireless） | 本家 PeriHub の HID++ 実装 | 既存の 0.13.0 系で実機確認済みの経路 |
| Corsair 経路 | IRONCLAW WIRELESS SE（VID `1b1c` / PID `2b32`） | **switcher 由来の Bragi 制御** | 本家 PeriHub の Corsair 対応は experimental（読み取り・ライティング試行）のため、制御の正にはしない |

重要な原則:

1. **デバイスを開くのは `Manager` のデバイスワーカーだけ**。GUI、トレイ、MCP、アプリ別切替は
   すべて同じ `Worker<T>` に要求を積む（`crates/perihub-core/src/manager.rs`, `worker.rs`）。
   MCP サーバーを別プロセスで起動して HID を二重に開かない。
2. **Corsair は残す**。他ブランドは削除計画の対象にするが、Corsair は IRONCLAW の制御経路として残す。
3. **RGB は UI とライブ制御を削るが、プロファイル内 LED データは残す**。
   `crates/perihub-core/src/hidpp/profile.rs` の `ProfileSettings::leds` と `LedEffect` の
   デコード／エンコードは削除しない（オンボードプロファイル保存で未変更 LED スロットを壊さないため）。
4. **Ironclaw の状態は正直に出す**。Software Mode を維持しているつもりでも実機が Hardware Mode に
   落ちていれば `sync_state` / `observed_mode` / `mode_loss_count` に反映する（switcher の実装を移植）。

---

## 2. PeriHub 0.15.0 の現行構造

### 2.1 ワークスペースとプロセス

| パス | 役割 |
|---|---|
| `Cargo.toml` | ワークスペース（`perihub-core`, `perihub-cli`, `xtask`, `app/src-tauri`。本フェーズで `perihub-mcp` を追加） |
| `crates/perihub-core` | プロトコル、デバイス検出、設定、電池、フォーカス、アプリ別切替、書き込みログ |
| `crates/perihub-cli` | `perihub-cli app profile 2` などを実行中のアプリへ送る CLI |
| `crates/xtask` | デバイス表・生成物の検証／生成 |
| `app/src-tauri` | Tauri 2 アプリ本体。ウィンドウ、トレイ、通知、自動起動、更新、GitHub 連携 |
| `app/src` | Svelte 5 + TypeScript の UI |
| `crates/perihub-mcp` | **本フェーズで追加**した MCP サーバーの土台（デバイス非依存） |

### 2.2 デバイス層（`crates/perihub-core/src/`）

| ファイル | 現行の役割・統合で使う入口 |
|---|---|
| `manager.rs` | `Manager`（`Clone`）、`DeviceStatus`、`Slots`、`Manager::start`。`mouse()` / `corsair()` でワーカーを返し、`status()` で一覧を返す。マウスは `poll_mouse`、Corsair は `poll_corsair` / `open_corsair_receiver` が検出・再接続する。 |
| `worker.rs` | `DeviceTask` と `Worker<T>`。1 デバイス 1 スレッド、`call()` は要求を直列化し、タイムアウトや `in_doubt` を管理する。**MCP の書き込みもここを通す**。 |
| `mouse.rs` | `MouseTask`（Logitech マウス）、`MouseInfo`、`MouseState`、`MouseLive`、`MouseProfile`。`state()`、`live()`、`active_profile()`、`set_active_profile()`、`switch_profile_if_enabled()`、`preview_dpi()`、`save_profile()`、`backups()`、`restore_backup()`、`undo_last_write()`。プロファイル保存は `backup_before_writing()` と `write_verified()` でバックアップ・読み戻しを行う。 |
| `hidpp/` | HID++ プロトコル。`models.rs` に G502 X 系のモデル、`profile.rs` にオンボードプロファイル形式と LED スロット、`receiver.rs` / `direct.rs` に受信機・直接接続のトランスポート。 |
| `corsair/mod.rs` | `BragiDevice`、`allowed()`、`MODELS`。現在は読み取りと experimental ライティング以外の `SET` を `allowed()` で拒否している。IRONCLAW 制御を許可するには、このポリシーを明示的に拡張する必要がある。 |
| `corsair/device.rs` | `CorsairTask` / `CorsairInfo`。接続時に firmware、mode、DPI、電池、ポーリングを読む。ライティングはセッション限定。 |
| `corsair/models.rs` | Corsair モデル表。`0x2B32` は `IRONCLAW WIRELESS SE`。Slipstream 受信機表 `RECEIVERS` もあるが、switcher が知る受信機 PID の一部（例 `0x2b1b`, `0x2b42`）は未登録。 |
| `battery.rs` | 電池のキャッシュ `entries()`、警告、`report()` / `forget()`。 |
| `writes.rs` | 読み取り専用モード `read_only()` / `refuse_if_read_only()` と書き込みログ。MCP も必ず通す。 |
| `undo.rs` | experimental 保存の 15 秒 undo と pending undo。 |
| `config.rs` | `AppConfig`、`AppRule` / `AppProfiles`、`LightingPreset`、`BackupEntry`、`config_dir()`。設定は `dirs::config_dir()/perihub/config.json`（Windows ではユーザープロファイル配下）、バックアップは同ディレクトリ配下 `backups/`。 |
| `app_profiles.rs` | `AppProfileEngine`。フォーカス変化を購読し、800 ms デバウンス、受信機マウスは 2 秒間隔、応答なしは 60 秒停止。マウスは `active_profile` の読み出しと `switch_profile_if_enabled()` のみ（メモリ書き込みなし）。 |
| `focus.rs`, `focus/` | 前景アプリ検出。Windows は 500 ms ごとの実行ファイル名ポーリング、Linux は Hyprland / KWin / GNOME 対応。 |
| `quick.rs` | トレイと `perihub-cli` 用のローカル IPC（127.0.0.1、トークン付き）。プロファイル切替・DPI レベル切替・プリセットのみ。 |
| `conflicts.rs` | G HUB / iCUE / OpenRGB / ckb-next などの競合検出。`corsair_programs_running()` に `icue.exe` がある。 |

### 2.3 アプリ本体（`app/src-tauri/src/`）

| ファイル | 役割 |
|---|---|
| `main.rs` | `AppState { manager, config, profiles, soft, game_lighting }`。`Manager::start()`、`AppProfileEngine::new()`、`focus::watch` の起動、トレイ構築、クイックアクションの `quick::serve`。本フェーズで MCP HTTP サーバーの起動を追加。 |
| `window.rs` | トレイメニュー、ツールチップ、電池行、終了処理。終了・更新時にデバイスを解放する。 |
| `battery.rs` | battery listener からトレイ・通知へ通知。 |
| `tray_text.rs` / `tray_support.rs` | トレイ文言の多言語化と、トレイが使えるデスクトップかの判定。 |
| `autostart.rs` | ログイン時自動起動。 |
| `commands.rs` | ウィンドウからの Tauri コマンド（`mouse_get_state`, `mouse_live`, `mouse_set_active_profile`, `mouse_preview_dpi`, `mouse_save_profile`, `mouse_backups`, `mouse_restore_backup` など）。 |
| `updates.rs` | GitHub Releases の updater。Windows でダウンロード・署名検証。 |
| `github.rs` | テストレポート送信。`REPOSITORY = "hex-dump/perihub"` と保管庫サービス名が本家固定。 |
| `app/src-tauri/tauri.conf.json` | `identifier: io.github.hexdump.perihub`、`publisher: hex-dump`、`homepage`、updater の `pubkey` と `endpoints` が本家向け。 |

画面は `app/src/pages/` にブランド／機能別（`Mouse.svelte`, `AppProfiles.svelte`, `CorsairDevice.svelte`,
`Peripheral.svelte`, `G300.svelte`, `Keyboard.svelte`, `GameLighting.svelte` など）がある。

---

## 3. 統合アーキテクチャ（次フェーズで実装する形）

### 3.1 追加・変更するモジュール

```
crates/perihub-core/src/
  ironclaw/
    mod.rs        Ironclaw 統合の入口・公開状態
    bragi.rs      switcher `src/bragi.rs` のパケット生成／解析を移植
    backend.rs    Ironclaw のデバイス trait・状態型・Disconnected/DryRun backend
    engine.rs     normal/lol のプロファイル状態、モード維持ループ、manual lock、履歴
    keys.rs       Forward=LeftCtrl 等のホールドキー送信、切替時の全キー解放（Windows）
  mcp.rs          `ManagerBackend`（Manager と MCP の結線）／HTTP 起動
  config.rs       既存 `AppConfig` に Ironclaw 設定と `mcp` 設定を追加
crates/perihub-mcp/
  protocol.rs     MCP JSON-RPC と v1 ツール定義
  backend.rs      `DeviceBackend` trait と結果型
  transport.rs    stdio / loopback Streamable HTTP
  fake.rs         テスト用フェイクデバイス
app/src-tauri/src/
  main.rs         MCP サーバー起動と AppState 共有
  window.rs       Ironclaw 状態のトレイ表示、終了時 Hardware Mode 復帰
  commands.rs     Ironclaw 用の Tauri コマンド（次フェーズ）
```

### 3.2 プロファイル・アプリ別切替の統合

- Logitech は既存の `AppProfiles`（`AppRule { app, lighting, mouse_profile }`）を使い、
  オンボードプロファイル番号を切り替える（メモリは書かない）。
- Ironclaw は switcher の **ホスト側プロファイル** `normal` / `lol` を持ち、
  同じフォーカス変化に対して Bragi の Software Mode 再適用・DPI・キーマスクを切り替える。
- `AppProfileEngine` を拡張し、1 つの `app` ルールから
  「Logitech のオンボードプロファイル」と「Ironclaw のホストプロファイル」の両方を適用できるようにする。
  `AppRule` に `ironclaw_profile: Option<String>` を足す案（または `IronclawConfig.rules` を
  `AppProfiles.rules` に統合する）を次フェーズで確定する。
- 既存の安定化（800 ms デバウンス、受信機 2 秒間隔、60 秒停止）は維持する。
  switcher の `ignored_processes`（StartMenuExperienceHost.exe 等）は
  `AppProfiles` の無視リストとして取り込む。switcher 既定の 300 ms デバウンスを優先するかは
  設定項目とし、既定は PeriHub の受信機保護（issue #124）を尊重する。
- 手動切替の「手動ロック」は switcher の `manual_switch(..., lock)` 相当を engine に持たせ、
  トレイ／MCP の手動切替がフォーカス切替に上書きされないようにする。
  （MCP v1 の `switch_profile` はまずオンボードプロファイル番号を対象にし、名前付き
  `normal`/`lol` はランタイム状態を共有する backend を追加してから対応する。）

### 3.3 指定されたキー割り当て・DPI

先生の指定値を次のように扱う。

| 項目 | 指定 | Logitech G502 X | Ironclaw SE |
|---|---|---|---|
| アプリ別プロファイル | `normal` / `lol`（LoL は `League of Legends.exe`） | オンボードプロファイル 1/2 を `AppProfiles` で切替 | ホストプロファイル `normal`/`lol` を `engine` で切替 |
| DPI | 800/800（X/Y とも 800） | `ProfileSettings.dpi_levels` を 800 に設定（既存の全ステージも 800 に揃える） | Bragi `0x21`/`0x22` に 800 を書く。Software Mode 再適用後も読み戻しで 800 を確認 |
| Forward（LoL 時） | `LeftCtrl`（ホールド） | オンボードプロファイルのボタンアクション `ButtonAction::Key` で `LeftCtrl` | Bragi キーマスクで標準動作を抑止し、Interface 2 通知を `SendInput`（スキャンコード、ホールド）で `LeftCtrl` に変換。切替・終了時は押下中キーを全解放 |
| dpi_up | `→` / `K` | `ButtonAction::Key` で右矢印／`K` を該当プロファイルに保存 | Bragi マスクで抑止し、押下通知を右矢印／`K` の `SendInput` に変換 |
| dpi_down | `←` / `G` | 同様に左矢印／`G` | 同様に左矢印／`G` |
| profile_up | `F5` / `M` | 同様に `F5`／`M` | 同様に `F5`／`M` |

**未確定として次フェーズ冒頭で確認する点:** 指示の `dpi_up=→/K` 等のスラッシュは、
本表では **normal 時 / lol 時**（→ が normal、K が lol）の順と解釈した。別解（Logitech / Corsair の別）の
可能性があるため、現物の G HUB / iCUE 設定および実機で突合してから書き込む。
また Ironclaw の現行 switcher は `lock_dpi_buttons` / `lock_profile_buttons` で
DPI／プロファイルボタンを**抑止のみ**している。指定のキー変換を Ironclaw にも適用するなら、
マスクを「抑止」のままにせず、Interface 2 通知からキーを送出する拡張が必要になる。

### 3.4 終了・切断時の安全性

- Ironclaw を Software Mode にしたまま終了しない。`IronclawTask` の `Drop`、`Manager` の解放処理、
  トレイ終了、Windows のログオフ／シャットダウン相当（`window::quit` 経路）で
  Bragi Hardware Mode (`0x01 0x03 0x00 0x01`) へ戻す。
- 押下中のキー（`LeftCtrl` 等）はプロファイル切替時・終了時に全解放する。
- `writes::read_only()` のときは一切の書き込みを拒否し、書き込みログに残す。

---

## 4. switcher からの移植対応表

### 4.1 Ironclaw 制御モジュール／モード維持

| switcher 側 | PeriHub 側の置き場所 | 移植方法・注意 |
|---|---|---|
| `src/bragi.rs`（64B パケット生成、DPI、電池、ポーリング、キーマスク、mode、heartbeat、Slipstream subdevice） | `crates/perihub-core/src/ironclaw/bragi.rs` | 定数・ビルダー・パーサーを移植。Windows の Report ID `0x00` 付き 65B 変換と `normalize_hid_read_report` は不要（PeriHub の `corsair::BragiDevice` / `hidpp::Transport` が吸収）。`RESOURCE_KEY_MASK=0x02`、`0x21/0x22` DPI、`0x03` mode、`0x0f/0x10` 電池、`0x12` heartbeat、`0x24` Slipstream 列挙を揃える。 |
| `src/device.rs`（`MouseBackend`、`ConnectionKind`, `BatteryInfo`, `HardwareReadback`, `SyncState`, `ModeWatchStatus`, `DisconnectedBackend`） | `crates/perihub-core/src/ironclaw/backend.rs` | trait 名は Ironclaw 用に分けて定義。`ModeWatchStatus` の全フィールド（`sync_state`, `applied_verified`, `last_verified_at_epoch_ms`, `last_readback_at_epoch_ms`, `observed_device_mode`, `observed_dpi_x/y`, `mode_loss_count`, `last_mode_loss_at_epoch_ms`, `last_mode_loss_reason`, `reapply_error`）をそのまま残す。 |
| `src/platform/windows.rs` の `WindowsBragiBackend`（HID open、USB/Slipstream 判定、`apply_profile`, `set_dpi`, `set_key_mask`, `read_battery`, `read_hardware_state`, `ensure_software_mode`, `shutdown_to_hardware_mode`） | `crates/perihub-core/src/ironclaw/backend.rs` + `corsair/device.rs` の利用 | 生の `CreateFile`/`WriteFile` は移植せず、PeriHub の `hidapi` 開局と `BragiDevice` を使う。装置検出・受信機チャンネルは `Manager::poll_corsair` / `open_corsair_receiver` を利用。`corsair/mod.rs::allowed()` は現状 `SET` が mode/lighting に限定されるため、Ironclaw 用の明示的な許可（mode, DPI, key mask, heartbeat）を追加し、experimental lighting と権限を混同しない。 |
| `src/mcp.rs` の `verify_and_maintain_hardware_state` / `handle_mode_loss_and_reapply`（5 秒ごとの読み戻し、mode/DPI 落下検知、Software Mode 再投入＋profile 再適用、再適用後の読み戻し、失敗回数管理） | `crates/perihub-core/src/ironclaw/engine.rs` と `Worker<IronclawTask>::tick()` | Win32 タイマーではなく、PeriHub の `DeviceTask::tick()` の戻り値（次回までの `Duration`）で周期実行する。モード落下は `SyncState::ModeLost` → `Reapplying` → `Verified` / `ReapplyFailed` として更新し、成功・失敗を実測値で報告する。heartbeat は既定 10 秒、読み戻しは既定 5 秒。 |
| `src/switcher.rs`（ルール評価、デバウンス、手動ロック、履歴） | `crates/perihub-core/src/ironclaw/engine.rs` | `ProfileSwitcher` の状態機械を移植。ただしフォーカス源は `focus.rs` を使い、`AppProfiles` と同一のルール評価に統合する。`SwitchReason` と履歴上限 50 は残す。 |
| `src/config.rs`（`ProfileConfig`, `AppRule`, `GeneralConfig`, `HotkeyConfig`） | `crates/perihub-core/src/config.rs` | `IronclawConfig`（profiles map, default_profile, auto_switch, debounce, mode_verify_interval_secs, heartbeat_interval_secs, battery_poll_interval_secs, lock_dpi_buttons, lock_profile_buttons, ignored_processes, rules）を追加。既存 `AppConfig` の `app_profiles` とルールを一本化する。 |
| `src/platform/windows.rs` の `send_key` / Interface 2 通知処理 / 押下中キー保持 | `crates/perihub-core/src/ironclaw/keys.rs` | `fires` を抑止したボタンの押下・解放をマスク差分から検出し、Windows は `SendInput`（`KEYEVENTF_SCANCODE`）でホールドキーを送出。PeriHub には既に `crates/perihub-core/src/softmacro/inject.rs` に `SendInput` 実装があるので、スキャンコード送出部分を再利用または共有化する。Linux は対象外（読み取りのみ）。 |
| `src/platform/windows.rs` の iCUE 稼働検知 | `crates/perihub-core/src/conflicts.rs` | 既存の `corsair_programs_running()`／`CORSAIR_PROGRAMS`（`icue.exe` を含む）を使う。iCUE と同時稼働時の警告・競合表示も既存の仕組みに載せる。 |
| `src/platform/windows.rs` の設定 UI への自動起動、`--dry-run`、`--probe` | `app/src-tauri/src/autostart.rs`、`Manager` の読み取り経路、Ironclaw backend の `DryRun` | 自動起動は既存実装を再利用。`--dry-run` は `ironclaw/backend.rs` のフェイク／ドライラン実装で再現。`--probe` は `CorsairInfo` / `ModeWatchStatus` に読み替える。 |

### 4.2 トレイ・状態提示・電池

| switcher 側 | PeriHub 側の置き場所 | 移植方法 |
|---|---|---|
| トレイのモード・DPI・電池表示、`sync_state` バッジ | `app/src-tauri/src/window.rs`、`tray_text.rs`、`crates/perihub-core/src/battery.rs` | Ironclaw の `ModeWatchStatus` を `Manager` の共有状態から `DeviceStatus`（または Ironclaw 専用 status フィールド）に載せ、ツールチップ／メニューに `sync_state`、実測 mode、`mode_loss_count` を出す。文言は `tray_text.rs` に追加する。 |
| 電池（`0x0f` / `0x10`、キャッシュ、定期更新） | `crates/perihub-core/src/battery.rs` + Ironclaw worker | `battery::report("corsair:2b32", ...)` として報告し、既存の battery listener／トレイ通知に載せる。`get_battery` は `refresh: true` で実機読み、false でキャッシュを返す。 |
| 設定画面・MCP からの状態提示（`get_status`） | MCP v2 以降（v1 は 6 ツールのみ） | v1 では `get_active_profile` の予約フィールド `sync_state` / `device_mode` を用意済み。`ModeWatchStatus` 全体を返す `get_status` を次フェーズで追加する。 |

### 4.3 G502 X 側（Logitech は既存実装を維持）

| 対象 | 置き場所 | 内容 |
|---|---|---|
| デバイス検出・インターフェース選択 | `crates/perihub-core/src/manager.rs`、`hidpp/models.rs` | 既存の `G502 X Wireless`（`0xC098` / `0x409F`, verified）を変更しない。名称を UI 上 `G502 X LIGHTSPEED` に揃えるかは次フェーズの UI 作業。 |
| オンボードプロファイル（DPI、ボタン、LED 保持） | `crates/perihub-core/src/mouse.rs`、`hidpp/profile.rs` | 形式 3・255B セクターの保存経路は継続利用。`save_profile()` のバックアップ・読み戻し・形式検証をそのまま使う。 |
| 非アクティブプロファイルの書込み | `crates/perihub-core/src/mouse.rs` | 次フェーズでのアプリ設定保存は「非アクティブ優先」で行い、`save_profile` の前後で読み戻しを確認する。 |
| 受信機での experimental 保存 | `crates/perihub-core/src/mouse.rs`, `undo.rs` | MCP からは experimental 保存を拒否し、ウィンドウの undo 確認 UI に誘導する（後述）。 |

---

## 5. MCP サーバーの置き場所と GUI／デバイス層の共有

### 5.1 構成

- **`crates/perihub-mcp`**（本フェーズ追加）
  - `backend.rs`: `DeviceBackend` trait と MCP の結果型。
  - `protocol.rs`: JSON-RPC 2.0/MCP（`initialize`, `ping`, `tools/list`, `tools/call`）と v1 ツール定義。
  - `transport.rs`: 標準入出力（改行区切り JSON-RPC）と loopback Streamable HTTP（`POST /mcp`, `GET /health`）。
  - `fake.rs` / `tests.rs`: フェイクデバイスによるユニットテスト。
  - 依存は `serde`, `serde_json`, `log` のみ。crate 自体はデバイスや Tauri を知らない。
- **`crates/perihub-core/src/mcp.rs`**
  - `ManagerBackend`: `DeviceBackend` の実装。`Manager::mouse()` が返す同じ `Worker<MouseTask>` を呼ぶ。
  - `serve(manager, host, port)`: loopback IP のみ受理し、`perihub_mcp::serve_http` を起動。
- **`app/src-tauri/src/main.rs`**
  - `AppState` を作成した後、`config.mcp.enabled` が true なら
    `perihub_core::mcp::serve(state.manager.clone(), &config.mcp.host, config.mcp.port)` を起動。
  - 設定は `crates/perihub-core/src/config.rs` の `McpConfig { enabled, host, port }`。
    既定は `enabled: true, host: "127.0.0.1", port: 17677`（switcher の 17676 と衝突しないよう 17677）。
  - GUI・トレイ・MCP は **同じ `Manager` の worker** を共有する。MCP は HID を直接開かず、
    `Worker::call` 経由なので GUI 操作と直列化され、読み取り専用モード・書き込みログも共通になる。
  - 将来 Ironclaw を追加するときは、`ManagerBackend` が接続中のデバイスに応じて
    Logitech（`MouseTask`）／Ironclaw（`IronclawTask`）を振り分けるか、
    `normal`/`lol` のランタイム状態を持つアプリ側 backend と合成する。v1 では Logitech のみ実結線。
  - 標準入出力 MCP はライブラリ関数 `serve_stdio` として実装・テスト済みだが、
    常駐アプリ本体から直接 stdio を喋る起動経路はまだ無い。次フェーズで
    `--mcp` ブリッジ（常駐 HTTP へ中継）または CLI 側の起動経路を追加する。
  - セキュリティ: 待ち受けは loopback IP のみに制限し、非 loopback の bind は拒否する。
    認証トークンはまだ無い（switcher と同じく loopback 前提）。必要なら
    `crates/perihub-core/src/quick.rs` の `ipc` トークン方式を次フェーズで流用する。

### 5.2 MCP v1 ツール（実装範囲）

| ツール | 内容 | 実結線（`ManagerBackend`） | 備考 |
|---|---|---|---|
| `get_battery` | 電池残量・充電状態（`refresh` で実機読み） | 結線済み | Logitech マウスのキャッシュ／`MouseTask::live()`。Ironclaw は次フェーズ |
| `get_active_profile` | アクティブプロファイル、DPI 情報、状態 | 結線済み | Logitech オンボード番号。`sync_state`/`device_mode` は予約（Logitech では省略） |
| `switch_profile` | プロファイル切替＋読み戻し | 結線済み | v1 は番号 ID（例 `"2"`）。`normal`/`lol` の名前解決はランタイム backend 追加後 |
| `get_dpi` | 現在 DPI、レベル、プロファイル | 結線済み | `MouseTask::state()` |
| `set_dpi` | DPI 変更 | 結線済み | 下記 5.3 の書き込みポリシー |
| `list_profiles` | プロファイル一覧（ID、有効、DPI レベル） | 結線済み | Logitech オンボード一覧 |

### 5.3 書き込み系の安全設計（実装済み）

1. **非アクティブプロファイル優先**
   - `set_dpi` で `persist: true` かつ `profile` 未指定なら、有効かつ非アクティブなプロファイルを選ぶ。
   - 明示的にアクティブプロファイルを指定した場合のみアクティブを書く。
   - RAM プレビュー（`persist: false`）はアクティブプロファイル専用。非アクティブを指定したらエラーにする。
2. **変更前バックアップ**
   - プレビュー: 変更前の実測 DPI を結果の `backup` と内部に保持し、読み戻し不一致時に元の DPI を再プレビューする。
   - 永続書き込み: `MouseTask::save_profile()` が全セクターを `backups/` に保存する。
     さらに MCP 側で書き込み前後のバックアップ ID を比較し、新規バックアップ ID を結果に返す。
3. **読み戻し確認**
   - プロファイル切替は `active_profile()` を再読出しして一致を確認。不一致なら旧プロファイルへ戻す。
   - DPI プレビューは `state().current_dpi`、永続書き込みは `save_profile()` の戻り `MouseState` の
     該当プロファイルのデフォルト DPI レベルを確認。
   - 永続書き込みが失敗または読み戻し不一致なら、新規バックアップ ID で `restore_backup()` を試みる。
4. **experimental 保存の拒否**
   - 受信機／Bluetooth／未テストメモリ形式の保存は、PeriHub のウィンドウで undo カウントダウンを
     見せずに MCP から確定できないため、v1 では拒否してウィンドウ利用を案内する。
   - 読み取り専用モードは `writes::refuse_if_read_only()` で拒否され、書き込みログに残る。
5. **検証範囲**
   - `perihub-mcp` のフェイクデバイスで、非アクティブ優先、バックアップ、読み戻し不一致時の復元、
     不正 DPI、未知ツール、stdio/HTTP をユニットテスト済み。
   - 実機（G502 X / Ironclaw）での MCP 書き込み・読み戻しはこのマシンに対象機が無いため未実施。

---

## 6. 残す／削る計画

### 6.1 残すもの

- Logitech G502 X の制御: `mouse.rs`、`hidpp/**`、`manager.rs` のマウス部分、`config.rs`、`undo.rs`、`worker.rs`。
- アプリ別切替: `app_profiles.rs`、`focus.rs`、`focus/`、`config.rs` の `AppProfiles`、`AppProfiles.svelte`。
- 電池: `battery.rs`、`app/src-tauri/src/battery.rs`、トレイ／通知、マウス画面のメトリクス。
- トレイ・通知・自動起動・設定保存: `app/src-tauri/src/window.rs`, `tray_text.rs`, `autostart.rs`, `commands.rs`, `config.rs`。
- バックアップ／復元: `undo.rs`、`config.rs` の backup、`MouseTask::save_profile/restore_backup`。
- **Corsair 全般**: `corsair/**`（IRONCLAW の Ironclaw 制御を追加したうえで残す）、`conflicts.rs` の iCUE 検出。
- MCP: `crates/perihub-mcp`、`crates/perihub-core/src/mcp.rs`、`McpConfig`。
- 診断（必要に応じて）: `perihub-cli`、`xtask`、レポート系は削除必須ではないが、個人フォークでは整理候補。

### 6.2 削る候補（次フェーズ以降、段階的に）

| 対象 | 主なファイル | 備考 |
|---|---|---|
| 他ブランドのドライバ | `crates/perihub-core/src/peripheral/**`, `g300.rs`, `logitech.rs` の非 G502 機器 | Corsair は対象外（残す）。`hidpp` の共有部分は残す。 |
| 他ブランド UI | `app/src/pages/CorsairDevice.svelte` は Ironclaw 用に残す／整理、`Peripheral.svelte`, `G300.svelte`, `QmkKeyboards.svelte`, `LogitechDevice.svelte`, `Keyboard*.svelte` など | Corsair 画面は Ironclaw の状態表示（mode/DPI/電池/割当）に置き換える。 |
| キーボード／旧 Logitech | `apex/**`, `keyboard.rs`, `hidpp/lighting.rs`, `light_memory.rs`, `hidpp/gkeys.rs` の不要部分 | G502 X のプロファイル機能に必要な HID++ 共通処理は残す。 |
| RGB／ゲーム連動 UI | `game_lighting/**`, `effects.rs`, `ledmap.rs`, `MouseLighting.svelte`, `KeyboardLighting.svelte`, `LogitechLights.svelte`, `GameLighting.svelte` | **`hidpp/profile.rs` の LED データ（`ProfileSettings.leds`, `LedEffect`）は削らない**。保存時に未変更 LED スロットを保持する既存処理も残す。 |
| テスト／レポート／USB 録画／GitHub 送信 | `usbcap/**`, `replay/**`, `report_devices.rs`, `app/src-tauri/src/github.rs` | 個人フォークでは削除候補。削除する場合は `github.rs` の URI 差し替え不要。 |
| ソフトウェアマクロ | `softmacro/**`, `macro_files.rs`, `soft_macros.rs`, `SoftMacros.svelte` | Ironclaw の `LeftCtrl` 送出に `softmacro::inject` の Windows 実装を再利用する場合は、必要な部分だけ残す。 |
| 他 Logitech マウスのモデル表 | `hidpp/models.rs` | 削除不要（小規模・上流追従のため残す）。 |

### 6.3 updater／アプリ識別子の自前差し替え計画

本フェーズでは計画のみ。実装時に次を変更する。

| 項目 | 現在 | 変更先（提案） |
|---|---|---|
| `app/src-tauri/tauri.conf.json` `identifier` | `io.github.hexdump.perihub` | `io.github.knamesk.perihub` |
| `productName` / `publisher` / `homepage` | `PeriHub` / `hex-dump` / `https://github.com/hex-dump/perihub` | フォーク名・`KnameSk`・`https://github.com/KnameSk/perihub` |
| updater `endpoints` | `https://github.com/hex-dump/perihub/releases/latest/download/latest.json` | `https://github.com/KnameSk/perihub/releases/latest/download/latest.json` |
| updater `pubkey` | 本家の公開鍵 | **フォーク専用の署名鍵ペアを新規生成して公開鍵だけを設定**。秘密鍵はリポジトリ外で管理し、GitHub Actions の secret に置く。鍵準備まで updater を無効化（プラグイン／設定を外す）して本家ビルドへ更新されないようにする。 |
| GitHub 連携 | `app/src-tauri/src/github.rs` の `REPOSITORY = "hex-dump/perihub"`、保管庫サービス名 `io.github.hex_dump.perihub` | `KnameSk/perihub` とフォーク用サービス名。テストレポート機能を削るなら不要。 |
| リリース CI / winget / README / Pages | `.github/workflows/release.yml`, `winget.yml`, `README.md`, `site/` が `hex-dump` 固定 | フォークのリポジトリ名・リリース URL・バッジに差し替え。上流追従の衝突を避けるため、削除／差し替えは別コミットにする。 |
| 設定ディレクトリ | `dirs::config_dir()/perihub`（`config.rs`） | 識別子を変えてもこのパスは `perihub` 固定なので、既存設定を引き継ぐ場合はこのまま。OS の自動起動・単一インスタンス・ストア識別は識別子に追随するため、移行時に旧設定のコピー確認を行う。 |

---

## 7. このフェーズの実装結果と残件

### 7.1 実装済み

- `mono/integration-v1` を上流 `v0.15.0`（`b03e825...`）から作成。`main` は未変更。
- `crates/perihub-mcp` を追加:
  - v1 6 ツール（`get_battery`, `get_active_profile`, `switch_profile`, `get_dpi`, `set_dpi`, `list_profiles`）
  - `DeviceBackend` trait、フェイクデバイス、stdio/loopback HTTP transport
  - 非アクティブ優先・バックアップ・読み戻し・不一致時復元のユニットテスト
- `crates/perihub-core/src/mcp.rs` を追加:
  - `ManagerBackend` が `Manager` の `Worker<MouseTask>` に直結
  - loopback 限定の HTTP サーバー起動
- `AppConfig` に `McpConfig` を追加し、`app/src-tauri/src/main.rs` で `AppState` の
  同じ `Manager` を使って MCP サーバーを起動する配線を追加。

### 7.2 未結線・未検証（ごまかしなし）

1. **Ironclaw の実制御は未実装**。本フェーズは設計と MCP 土台まで。
   `ironclaw/*` のモジュール、Bragi 許可ポリシー拡張、モード維持ループ、キー送出、設定 UI、
   トレイ表示は次フェーズ。`ManagerBackend` も Ironclaw をまだ返さない。
2. **MCP の名前付きアプリプロファイル（normal/lol）** は、`AppProfileEngine` と
   フォーカス状態を共有するランタイム backend が未接線。v1 は Logitech オンボード番号のみ。
3. **`sync_state` 等の状態提示** は型の予約フィールドまでは用意したが、Ironclaw の
   `ModeWatchStatus` を `DeviceStatus`／MCP に載せる実装は次フェーズ。
4. **MCP の stdio 入口** はライブラリ内では実装・テスト済みだが、常駐アプリの
   `--mcp` ブリッジや CLI 起動経路は未実装。現状の常駐サーバーは
   `http://127.0.0.1:17677/mcp` のみ。
5. **実機検証**: このマシンに G502 X／Ironclaw が無いため、MCP の実機読み書き、
   Ironclaw の mode 維持・Forward=LeftCtrl、DPI 800/800、キー割り当ては未実施。
6. **Tauri アプリ本体のビルド確認**: `cargo test -p perihub-core --lib` と
   `cargo test -p perihub-mcp` は実行済み。`app`（Tauri）はこのマシンに
   WebKitGTK/GTK の開発ファイルが無く、`cargo check -p perihub-app` は未完了。
   Windows 実機または CI でのビルド確認が必要。
7. **updater／識別子／CI の差し替え** は計画のみ（6.3）。署名鍵の準備が必要。
8. **キー割り当てのスラッシュ解釈** は 3.3 の要確認事項。実機設定と突合するまで書き込み設定を確定しない。

### 7.3 次フェーズへの引き継ぎ

1. 先生の現物 G HUB / iCUE 設定を確認し、3.3 のキー割り当て表と DPI ステージ構成を確定する。
2. `ironclaw` モジュールを実装し、`Manager` の Corsair 検出から `IronclawTask` を開く。
   受信機 PID（`0x2b1b`, `0x2b42` 等）の追加も行う。
3. `ModeWatchStatus` を `Manager` の共有状態・トレイ・MCP に載せ、モード落下検知と
   自動再適用の失敗を正直に表示する。
4. Tauri のビルド環境（Windows 実機または GitHub Actions）で `app` を確認し、
   MCP サーバー起動、トレイ表示、終了時 Hardware Mode 復帰を実機検証する。
5. 自前 updater の鍵とリリース CI を整備し、識別子を変更する。

---

## 8. フェーズ2の実装結果（2026-12-20）

### 8.1 実装済み

- **Ironclaw モジュール（`crates/perihub-core/src/ironclaw/`）を追加**
  - `bragi.rs`: スイッチャー `src/bragi.rs` の 64B パケット生成・解析、DPI、電池、ポーリング、
    key mask、mode、heartbeat、Slipstream Resource 0x24 列挙、Interface 2 通知解析を移植。
    `to_hid_write_report` / `normalize_hid_read_report` もテスト用に残した。
  - `backend.rs`: スイッチャーの `MouseBackend` 相当を `IronclawBackend` として移植し、
    `ConnectionKind` / `BatteryInfo` / `HardwareReadback` / `SyncState` / `ModeWatchStatus`
    （`sync_state`, `applied_verified`, `observed_device_mode`, `observed_dpi_x/y`,
    `mode_loss_count`, `last_mode_loss_*`, `reapply_error` 等）を保持。`DisconnectedBackend`
    （フェイルラウド）、`DryRunBackend`、`RealBragiBackend` を実装。`RealBragiBackend` は
    Manager が所有者の `corsair::BragiDevice` を受け取り、HID を二重に開かない。
    `corsair::BragiDevice` に `ironclaw_exchange` を追加し、許可ポリシーは実験的ライティングの
    `allowed()` と別の `allowed_ironclaw()`（mode / DPI X,Y / polling / key mask Resource 0x02 /
    Slipstream Resource 0x24 / heartbeat のみ。ライティング Resource 0x01 は不許可）で管理する。
    Slipstream 列挙の read-only コマンドは読み取り専用モードでも許可する。
  - `engine.rs`: `ProfileSwitcher`（スイッチャーのルール評価、デバウンス、手動ロック、履歴 50 件）
    を移植し、`IronclawEngine` に
    - 接続時の Software Mode 投入＋プロファイル適用
    - 設定間隔（既定 5 秒）ごとの `PROP_MODE` / `PROP_DPI_X` / `PROP_DPI_Y` 読み戻し
    - Software Mode 落下・DPI 不一致・読み戻し失敗の検知（`mode_loss_count`、理由、時刻を記録）
    - Software Mode 再投入＋アクティブプロファイル（DPI・ポーリング・key mask・actions）再適用
    - 再適用後の読み戻し成功時のみ `Verified`、不一致・読み戻し失敗時は `ReapplyFailed` /
      `applied_verified=false` / `reapply_error`（黙って正常を装わない）
    - 設定間隔（既定 10 秒）の heartbeat、Interface 2 の Slipstream 再接続通知・heartbeat 失敗を
      契機にした即時再検証、電池ポーリング（既定 60 秒）と `battery::report("corsair:2b32", ...)`
    を実装。`IronclawTask` は `DeviceTask::tick()` の戻り値で周期実行し、Manager の worker 上で
    直列化される。終了・解放時は held key 全解放と Hardware Mode 復帰（スリープ設定コマンドは
    一切送らない）。
  - `keys.rs`: キー名→Windows スキャンコード表（`LeftCtrl`, `K`, `G`, `F5`, `M`, `Right`, `Left` 等）と
    `ButtonAction`（`Default`/`Disabled`/`KeyHold`）を移植。Interface 2 の押下・解放差分から
    held key を管理し、プロファイル切替・key mask 書込み・切断・終了時に全解放する。
    Windows の送出は新設の `softmacro::inject::send_scancode`（既定の `SendInput`
    `KEYEVENTF_SCANCODE` 経路）を再利用。Linux は注入を行わずエラーを返し、状態機械は
    フェイク sender のユニットテストで担保する。
    Interface 2 通知のリスナーは Manager が同じ親 PID の interface 2 コレクションを
    hidapi で開いて渡し（hidapi は read-write 失敗時に read-only で再試行する）、
    見つからない場合は警告をログに残してキー割り当てだけが利用できない状態にする。
  - `config.rs`: `IronclawConfig`（`normal`/`lol` プロファイル、既定 DPI 800/800、normal:
    `dpi_up=Right` / `dpi_down=Left` / `profile_up=F5`、lol: `forward=LeftCtrl` / `dpi_up=K` /
    `dpi_down=G` / `profile_up=M`、`profile_down=disabled`、LoL ルール、ignored_processes、
    debounce 300ms 等）を既存 `AppConfig` に追加。`serde(default)` により旧 config.json は
    既定値で読める。`validate` / `effective_polling_rate` / `effective_button_actions` /
    `effective_key_mask` を実装。
- **Manager 統合**: `Manager::start` が `IronclawConfig` を受け取り、検出した
  `0x2b32`（USB 直結）を `IronclawTask::open_direct`、受信機経由を `IronclawTask::open_behind`
  で開く。受信機 PID は `ironclaw::bragi::SLIPSTREAM_DONGLE_PIDS` 拡張により `0x2b1b`, `0x2b42`
  等も認識する（既存 `corsair/models.rs` の表と protocol ページ試験は変更しない）。既存の
  Corsair 受信機経路で `0x2b32` が見つかった場合も Ironclaw 経路へ分岐する。
  `DeviceStatus.ironclaw: Vec<IronclawStatus>`、`Manager::ironclaw()`、
  `release_ironclaw()`（終了・更新・read-only 移行時）、`resume_ironclaw()`（read-only 解除時）を追加。
  アプリ本体の quit / 更新 / read-only 切替経路からこれらを呼ぶ。
- **アプリ別プロファイル自動切替**: `AppProfileEngine` のフォーカス検知（既存の 800ms デバウンス、
  受信機保護は維持）から同じフォーカス文字列を Ironclaw worker の
  `on_foreground_change` に渡す。Ironclaw 側は自前のルール・デバウンス（既定 300ms）・
  手動ロック・無視プロセスで処理する。Ironclaw 接続時のデバイス変更時にも現在のフォーカスを
  再評価する。main.rs は `ironclaw.auto_switch` が true でもフォーカス監視を開始する。
- **MCP 結線**:
  - `perihub-mcp` に `get_status` ツールを追加（`StatusInfo`）。`DeviceBackend` に
    `get_status` を追加し、フェイク backend と `/health` にも反映。`GET /health` は
    `status` に `sync_state` / `mode_loss_count` / アクティブプロファイル等を返す。
  - `ManagerBackend` は Logitech マウスと Ironclaw を同じ `Manager` の worker 経由で扱う。
    Logitech 非接続・Ironclaw 接続時:
    `get_battery`（refresh=true は Bragi 読み、false はキャッシュ、電池キャッシュへ報告）、
    `get_active_profile`（プロファイル名・DPI・`sync_state`・observed mode）、
    `list_profiles`（normal/lol）、`switch_profile`（名前解決、MCP v1 は手動ロックを掛けない）、
    `get_dpi`、`set_dpi`（アクティブプロファイルの RAM プレビューのみ）を結線。
    `get_status` は Ironclaw 接続時は Ironclaw を、非接続時は Logitech または `none` を返し、
    両方接続時は `logitech_active_profile` も含める。
  - 既存 `set_dpi` の Logitech 経路（非アクティブ優先・バックアップ・読み戻し・復元）は維持。

### 8.2 一部実装・未実装・残件（ごまかしなし）

1. **実機検証は未実施**（このマシンに対象機なし）。鉄道の実挙動、特に Slipstream 経由の
   `IronclawTask::open_behind`（Resource 0x24 列挙、endpoint 0x09）、Windows の Interface 2
   リスナー（MI_02 の選択・read-only fallback）、`Forward→LeftCtrl`、DPI±/プロファイルボタンの
   キー送出、Software Mode 落下の自動復帰と `SleepModeEnabled=false` の非干渉は次フェーズの実機確認とする。
2. **`set_dpi` の `persist=true` は Ironclaw では未対応**。`config.json` への Ironclaw
   プロファイル保存経路がまだないため、ツールは明示的に拒否する（アクティブプロファイルの
   RAM プレビューのみ可）。非アクティブのプロファイル変更も同様に未対応。理由は
   Manager が `AppConfig` 全体を所有しておらず保存コールバックをまだ持たないため。
3. **Ironclaw 用の追加 MCP ツールは未追加**。`set_key_assignment` や `set_auto_switch` は
   フェーズ1の v1 6ツールに含まれず、今回の要求も `get_status` 追加まで。キー割り当ては
   `config.json` の `ironclaw.profiles.*.buttons` で設定し、engine が Interface 2 通知から送出する。
   手動ロックは engine に実装済みだが、MCP v1 には解除ツールがないため `switch_profile` は
   ロックを掛けない。トレイ／UI からの Ironclaw 操作用コマンドも未追加。
4. **トレイ／ウィンドウ UI の Ironclaw 表示は未実装**。`DeviceStatus.ironclaw` と MCP
   `/health` / `get_status` には同期状態を載せたが、`app/src` の Svelte UI や `tray_text.rs`
   の表示更新は次フェーズ。
5. **スイッチャー `config.toml` からの読み込み移行は未実装**。PeriHub の設定は JSON で、
   `perihub-core` に TOML パーサーの依存を追加していないため、設計メモに留めた
   （`IronclawConfig` の型・既定値・意味は 1:1 に対応させてあり、将来 TOML 依存を追加するか
   外部スクリプトで変換する）。
6. **Linux では Ironclaw は読み取り中心**。Interface 2 のキー通知と `SendInput` 相当の注入は
   Windows 実装のみ。Linux は Software Mode への書き込みが `writes::allow` で拒否されない範囲で
   Bragi 制御を行うが、キー注入は不可（`SystemKeySender` がエラー）。テストはフェイク sender で実施。
7. **`ManagerBackend` の優先順位**: Logitech と Ironclaw が同時に接続されている場合、既存の
   `get_battery` / `get_active_profile` / `list_profiles` / `switch_profile`（数値 ID） /
   `get_dpi` / `set_dpi`（profile 未指定）は Logitech を優先する。Ironclaw は名前付き
   プロファイルと `get_status` で見える。両デバイスの同時操作を完全に分離する API は次フェーズ。
8. **Windows CI は未実行**。`.github/workflows/windows-build.yml` を追加したが、この Linux
   マシンからは GitHub Actions を実行できない（push 禁止）。ローカルでは Linux 向けの
   `cargo test`、Linux/Windows-GNU ターゲット向けの `cargo check` / `clippy` を
   クロスツールチェイン（zig cc + windres）で確認した。MSVC の windows-latest と Tauri の
   実際のバンドル（NSIS）は未検証。
9. **mode 監視の割り込み契機**: Interface 2 の再接続通知や heartbeat 失敗は `AtomicBool` で
   engine に伝えるが、worker の次回 tick（最大で mode_verify_interval_secs）まで待つ。
   readiness を即時 wake する仕組みは次フェーズ（検知遅延は最大 5 秒程度）。
10. **読み戻し失敗の扱い**: スイッチャー修正3と同じく、読み戻しの失敗（タイムアウト含む）も
    モード落下として再適用を試み、再適用後の読み戻し失敗時は `ReapplyFailed` /
    `applied_verified=false` を返す。この状態機械はフェイク backend のユニットテスト
    （落下検知→再適用→Verified、読み戻しタイムアウト、再適用後読み戻し失敗、ensure 失敗からの回復、
    tick 周期）で担保済み。

### 8.3 テスト・検証結果（このフェーズ）

- `cargo test -p perihub-core --lib`: **996 passed / 0 failed**（フェーズ1の 968 件 + 新規 28 件。
  回帰なし）。
- `cargo test -p perihub-mcp`: **12 passed / 0 failed**（フェーズ1の 11 件 + `get_status` 1 件）。
- `cargo test -p perihub-core -p perihub-mcp -p perihub-cli` の integration tests を含む実行でも
  全件パス（core: lib 996 + integration 66、cli: 2 + integration 2）。
- `cargo clippy -p perihub-core -p perihub-mcp -p perihub-cli --all-targets -- -D warnings`: パス
  （Linux、および x86_64-pc-windows-gnu クロスチェック）。
- `cargo check -p perihub-app --target x86_64-pc-windows-gnu` / clippy（Windows-GNU クロス）: パス。
  ただしこれは Linux 上の zig + mingw windres 補助によるクロスチェックであり、MSVC 実機ビルドではない。

### 8.4 次フェーズ（実機）への引き継ぎ

1. メイン PC の Windows 実機で `cargo test` / `cargo check -p perihub-app` / Tauri ビルドを
   Actions（`.github/workflows/windows-build.yml`）またはローカル MSVC で確認する。
2. IRONCLAW SE を USB 直結・Slipstream 受信機（0x2b1b/0x2b42 含む）で接続し、
   - Software Mode 維持、5 秒読み戻し、落下→再適用→`verified` 復帰、`mode_loss_count`
   - Interface 2 通知から `Forward→LeftCtrl`（LoL）、`→/K`、`←/G`、`F5/M` の送出と全キー解放
   - DPI 800/800 の読み戻し、電池読み取り、終了時 Hardware Mode 復帰
   - iCUE 終了後のスリープ設定（`SleepModeEnabled=false`）が保たれること
   を、独立 probe / ログ / MCP `get_status` で突合する。
3. `set_dpi` の永続化、Ironclaw 設定 UI、トレイ表示、MCP `set_auto_switch` /
   `set_key_assignment`、スイッチャー TOML 移行、即時 wake-up を次フェーズで実装する。

## 9. MonoHub への改名（2026-12-20）

### 9.1 実施内容

1. **表示名**
   - `app/src-tauri/tauri.conf.json` を変更:
     - `productName`: `PeriHub` → `MonoHub`
     - `mainBinaryName`: `MonoHub` を追加（`tauri build` が Rust の出力バイナリを
       `MonoHub` / `MonoHub.exe` にリネームしてバンドルする。`Cargo.toml` の `[[bin]] name`
       は内部ターゲット名として `perihub` のまま残した）
     - ウィンドウ `title`: `PeriHub` → `MonoHub`
   - `app/index.html` のタイトル、`app/src` の UI文字列（9言語の i18n カタログ、
     トレイ／通知の `tray_text.rs` 9言語、エラー、About／Credits、設定画面、
     レポート見出しなど）を `MonoHub` に統一。`THIRD-PARTY-NOTICES.md` もアプリ同梱物
     および Credits ダイアログで表示されるため `MonoHub` に更新。
   - `perihub-core` / `perihub-mcp` / `perihub-cli` のユーザー・クライアント可視の
     エラー文字列、ログ、MCP ツール説明、テストレポート見出しも `MonoHub` に更新。
   - 内部名は互換性と最小差分のため維持:
     - crate 名・モジュール名・`perihub-cli`・Rust の `[[bin]] name`・ログファイル名
       `perihub.log` / `perihub.old.log`・Linux udev rule 名・環境変数
       `PERIHUB_BUILD` / `PERIHUB_PAGE` / `PERIHUB_GITHUB_CLIENT_ID`
     - GameSense/GSI のファイル名 `gamestate_integration_perihub.cfg` と
       `coreProps.json` の `perihub` キー。マーカー文字列は新しい
       `MonoHub game lighting` を書きつつ、旧 `PeriHub game lighting` も自前ファイルとして
       認識する（既存ファイルを更新・削除できるようにするため）。
     - USBPcap の未完了マーカー `%PROGRAMDATA%\PeriHub\usb-recording-unfinished`
       （旧 PeriHub が残した USBPcap を引き続き検出するため）
     - GNOME/KWin の D-Bus 名・拡張 UUID `perihub-focus@hex-dump.github.io`・Flatpak /
       desktop / metainfo の `io.github.hex_dump.perihub`、MSIX の
       `PeriHubStartup`、GitHub App の `REPOSITORY` / keyring サービス名
     - `localStorage` キー（`perihub.theme` 等）、i18n キー
       `mouse.blind.lastByPeriHub`、レポート埋め込みマーカー
       `<!-- perihub:report ... -->` / `perihub:report`、`perihub:transcript` 等の
       内部形式

2. **識別子**
   - `app/src-tauri/tauri.conf.json` の `identifier` を
     `io.github.hexdump.perihub` → `com.namesk.monohub` に変更。
   - 追随した箇所:
     - 単一インスタンス: `tauri-plugin-single-instance` は設定の識別子を自動で使うため追加変更なし。
       旧 PeriHub とは別インスタンスとして共存できる。
     - updater: 下記 9.2 のとおり無効化。
     - ログフォルダ（Windows）: `%LOCALAPPDATA%\com.namesk.monohub\logs`。
       Linux は `~/.local/state/monohub`（内部パスをアプリ名に合わせた）。
     - 自動起動エントリ名: Tauri の `package_info().name` が `productName` 由来の
       `MonoHub` になるため、新しい Run エントリ／タスクマネージャ表示は `MonoHub`。
     - 設定フォルダ: `perihub-core` の `config_dir()` を `dirs::config_dir()/monohub`
       に変更（識別子とは別管理だったため明示的に移行。下記 4. 参照）。
     - deep link: 該当する設定・プラグインはこのリポジトリには存在しない。
   - Linux の D-Bus / GNOME 拡張 / Flatpak / desktop / metainfo のアプリ ID は引き続き
     旧 `io.github.hex_dump.perihub` 系。今回の scope（アプリ表示名と Tauri 識別子）では
     変更していない（9.4 残件）。

3. **updater の無効化（本家リリースで上書きされないため）**
   - `tauri.conf.json` から `plugins.updater` 全体（上流の `pubkey`、`endpoints`、
     `windows.installMode`）を削除。
   - `main.rs` から `tauri_plugin_updater` プラグインの登録を削除。
   - `updates.rs` に `ENABLED = false` を追加し、`supported()` は false、
     `notice_kind()` は None を返す。`watch()` は起動時に無効のログを出して即 return、
     `find()` / `update_check` / `update_install` は `DISABLED_REASON` を返す。
     これにより自動チェック・ダウンロード・インストールの経路はすべて遮断される。
     設定画面の更新セクションは `updates_supported=false` / `update_notice=null` により
     表示されない。`tauri-plugin-updater` の依存自体は自前鍵での再有効化のため残した
     （プラグイン未登録・コードはすべて `ENABLED` でゲート済み）。

4. **設定・プロファイルの移行**
   - 設定（`config.json`）は旧 `dirs::config_dir()/perihub` から新
     `dirs::config_dir()/monohub` へ:
     - `AppConfig::load_checked()` で、新フォルダに `config.json` が無く旧フォルダに
       ある場合、`config.json` と `config.json.bak` を一時ファイル経由のアトミック書き込みで
       コピーする。旧ファイルは消さない。
     - コピーに失敗した場合（書き込み不可など）は、旧 `config.json` をそのまま読む
       フォールバックを行い、デフォルト設定への黙った喪失を避ける。次回保存時は新フォルダに
       書き込まれる。
     - 新フォルダに既に `config.json` がある場合は上書きしない。
   - WebView の localStorage（テーマ、言語、プロファイル名、セーブテスト履歴・未完了メモ等）は
     識別子変更で保存先が変わるため、`app/src-tauri/src/migration.rs` を追加:
     - 起動時、最初のウィンドウ生成前に旧識別子フォルダ
       `io.github.hexdump.perihub` から新 `com.namesk.monohub` へコピーする。
       Windows は WebView2 の `EBWebView` フォルダ（localStorage を含むブラウザデータ一式）、
       Linux / macOS は旧データフォルダ全体を、一時フォルダにコピーしてからリネームする
       （途中失敗で半端なデータを残さない）。旧フォルダは消さない。
     - 旧 PeriHub が起動中でファイルを掴んでいる等でコピーに失敗した場合は、ログに残し、
       ウィンドウに警告を表示し、次回起動時に再試行する（`config_problem` の表示に追記）。
       WebView データの移行は設定ファイルのような読み取りフォールバックができないための扱い。
     - Windows のログフォルダも新識別子配下へ移る。旧ログファイルはコピーせず旧フォルダに残る。
   - **移行対象外（旧フォルダに残るもの）**: `backups/` 配下のデバイスバックアップ、
     `save-test-unfinished.json`、`remembered-settings.json`、`taken-buttons/`、
     GNOME 拡張・Flatpak の印、`ipc` / `devices.lock`（実行時用）。旧 `perihub` フォルダは
     消していないため、必要なものは手動で参照・コピーできる。自動起動の Run エントリも
     旧 `PeriHub` 名のまま残る（新しい `MonoHub` の設定は独立）。

5. **MCP**
   - `crates/perihub-mcp/src/lib.rs` の `SERVER_NAME` を `MonoHub` に変更。
     `initialize` の `serverInfo.name` と `GET /health` の `server` が `MonoHub` になる。
   - 待ち受けポート（既定 `17677`）・ホスト（loopback のみ）・ツール名（`get_status`,
     `get_battery`, `get_active_profile`, `switch_profile`, `get_dpi`, `set_dpi`,
     `list_profiles`）は変更していない。ツール説明・エラー文のアプリ名は `MonoHub` に更新。

### 9.2 updater の残件

- 自前の署名鍵ペアは未生成。次の手順で再有効化する:
  1. Tauri updater の鍵ペアを生成し、秘密鍵はリポジトリ外（GitHub Actions の secret 等）で管理、公開鍵を `tauri.conf.json` の `plugins.updater.pubkey` に設定。
  2. 自前の配信先 URL を `plugins.updater.endpoints` に設定（上流 `hex-dump/perihub` を指さない）。
  3. `main.rs` に `tauri_plugin_updater::Builder::new().build()` の登録を戻す。
  4. `updates.rs` の `ENABLED` を true にし、`supported()` / `notice_kind()` / `watch()` / `update_check` / `update_install` の動作を実機で再検証する。
  5. `tools/release.py` やリリース CI の成果物名（現在は上流 `PeriHub_...` 前提）を `MonoHub` 名に合わせる。
- それまでは自動更新・手動チェック・インストールはすべて無効のままにする（本家 PeriHub のリリースで上書きされない）。

### 9.3 テスト・検証結果

- `cargo test -p perihub-core -p perihub-mcp`: パス。
  - `perihub-core` lib: **1000 passed / 0 failed**（前フェーズ 996 + 新規 4:
    設定移行 2、GSI 旧マーカー認識 2）。
  - `perihub-core` integration: 13 バイナリ・66 passed / 0 failed。
  - `perihub-mcp`: **12 passed / 0 failed**。
- `cargo clippy -p perihub-core -p perihub-mcp -p perihub-cli --all-targets -- -D warnings`: パス。
- `cargo check -p perihub-app --target x86_64-pc-windows-gnu`: パス。
- `cargo check --tests -p perihub-app --target x86_64-pc-windows-gnu`: パス。
- `cargo clippy -p perihub-app --target x86_64-pc-windows-gnu`: パス。
  - これは Linux 上の zig cc（C コンパイル）＋ mingw windres 補助によるクロスチェックで、
    MSVC・NSIS バンドル・実機ビルドは未検証。
- フロントエンド（補足）:
  - `app` で `npm run check`: 0 errors / 0 warnings。
  - `app` で `npm run build`: 成功（`dist/` 生成）。
  - `npm test -- --testTimeout=20000`: 63 files / **799 tests passed**。
    （このマシンでは既定の 5 秒 timeout だと i18n の placeholder テストが高負荷時に
    タイムアウトするが、単独実行では全件パスする。）

### 9.4 残件・未対応

1. **自前 updater 鍵と再有効化**（9.2）。上流エンドポイント／公開鍵は削除済み。
2. **配布まわりの完全ブランド化は未実施**:
   - `tauri.conf.json` の `publisher`（`hex-dump`）・`homepage`（上流 URL）はそのまま。
   - `README.md`、site、docs、`.github` のワークフロー・issue テンプレートは上流名のまま。
     GitHub issue フォームのラベル `What PeriHub saw` は上流リポジトリのフォームと一致させる
     必要があるため残しており、アプリのレポートプレビュー／コピーにもこのラベルが出る
     （GitHub リポジトリ名変更は今回の scope 外）。
   - Linux packaging（Flatpak / desktop / metainfo / GNOME 拡張 / udev rule）の成果物名・
     アプリ ID・D-Bus 名、MSIX の `PeriHubStartup` / `PeriHub.Test` と `store.rs` の
     起動タスク ID、GitHub 連携の `REPOSITORY` / keyring サービス名、winget / AUR /
     リリーススクリプトの `PeriHub_...` 名は未変更。特に `mainBinaryName` を `MonoHub` に
     したため、MSIX の `build.ps1` / `AppxManifest` をそのまま使うと実行ファイル名
     （`perihub.exe` 前提）と合わない。Windows Store パッケージや Linux パッケージを
     作成するフェーズで別途更新が必要。
3. **設定フォルダの残データ移行**: 9.1 のとおり、デバイスバックアップ・未完了セーブテスト
   メモ・remembered-settings 等は新フォルダへコピーしていない。旧フォルダは残る。
   必要な場合は次フェーズでコピー移行を追加する。
4. **旧アプリとの共存時の注意**: 単一インスタンスとデバイスロックは設定フォルダ／識別子に
   紐づくため、旧 PeriHub と MonoHub は別プロセスとして同時に起動できる。両方を同時に
   動かすと同一デバイスへ別々に制御要求を送る可能性があるため、通常はどちらか一方だけを
   動かす。Linux のフォーカス連携 D-Bus 名・GNOME 拡張も旧 PeriHub と共通のため、
   同時起動時は先に所有した側だけが有効になる。
5. **実機検証**: Windows 実機での Tauri ビルド（NSIS/インストーラでの `MonoHub.exe` 名、
   自動起動、単一インスタンス、既存 PeriHub との共存、移行後の localStorage 復元）は
   このマシンでは未実施。電源・I/O 実機は対象外のまま。

## 10. MCP サーバーが待ち受けないバグの修正（2026-12-20）

### 10.1 原因

メイン PC 実機検証（コミット 583306d 相当）で、起動ログに
`MCP server listening on http://127.0.0.1:17677/mcp` が出るのに
`127.0.0.1:17677` にソケットが無く、`GET /health` も MCP `initialize` も
connection refused になる症状が 2 回再現した。

- 原因は、起動直後に `HttpServer` ハンドルが drop され、サーバーが自分で停止していたこと。
  - 583306d の `app/src-tauri/src/main.rs:279-282` は `perihub_core::mcp::serve(...)` の
    `Ok(server)` の腕で `server.local_addr()` をログに出したあと、`server` を保持せずに
    腕を抜けていた。腕の終わりで `HttpServer` が drop される。
  - 583306d の `crates/perihub-mcp/src/transport.rs:74-78` の `impl Drop for HttpServer` は
    `shutdown()` を呼び、`shutdown()`（同 66-71）は停止フラグを立てて accept スレッドを
    join する。スレッドが終わると `TcpListener` も drop され、ソケットが閉じる。
  - `listening` のログは drop の直前（main.rs:280）に出るため、
    「ログは出るが待ち受けていない」状態になる。accept ループは 20 ms ごとの
    `WouldBlock` で停止フラグを見るだけなので、ログ直後にソケットは閉じる。
- 設定の移行は原因ではない。
  - `McpConfig` は `#[serde(default)]`（`crates/perihub-core/src/config.rs:55-70`）で、
    旧 config.json に `mcp` が無くても `enabled: true, host: "127.0.0.1", port: 17677` になる。
  - `listening` ログが出たことは `enabled == true` で `serve` が `Ok` を返した
    （bind 成功）ことを示す。bind 失敗や無効化の場合は `Err` 腕の
    `the MCP server is not available` が記録されるはずで、症状のログと一致しない。

### 10.2 修正

- `crates/perihub-mcp/src/transport.rs`: `HttpServer` の `Drop` による自動停止を廃止した。
  ハンドルを drop しても accept ループと `TcpListener` はプロセス終了まで動き続け、
  停止は明示的な `shutdown()` だけにする。`shutdown()` の join 失敗（accept スレッドの panic）も
  error ログに残す。
- 起動失敗のログ: `serve_http` の bind、`set_nonblocking`、スレッド生成の失敗を
  `log::error!` で明示的に記録するようにした。`main.rs` の起動失敗ログも warn から error にした。
- `app/src-tauri/src/main.rs`: 起動した `HttpServer` を `AppState.mcp_server` に保持し
  （main.rs:282-289）、`RunEvent::Exit` で `shutdown()` する（main.rs:471-476）。
  `crates/perihub-core/src/mcp.rs:13` で `HttpServer` をアプリから扱えるよう再公開した。

### 10.3 再現テストと結果

- `crates/perihub-mcp/src/tests.rs` に
  `the_server_keeps_listening_after_its_handle_is_dropped` を追加した。
  `serve_http(FakeDevice::new(), 127.0.0.1:17677)` でサーバーを起動し、main.rs と同じく
  ハンドルを drop したあと、実際に `127.0.0.1:17677` へ `GET /health` と MCP `initialize` の
  HTTP リクエストを送って応答を確認する。
- 修正前（583306d の `Drop` あり）、同テストは `TcpStream::connect(127.0.0.1:17677)` で
  `ConnectionRefused`（os error 111）となり **失敗**した。
- 修正後、同テストは **成功**（`GET /health` が 200 と `server: MonoHub`、
  `initialize` が `serverInfo.name: MonoHub` を返す）。

### 10.4 テスト・検証結果

- `cargo test -p perihub-core -p perihub-mcp`: 全件パス。
  - `perihub-core` lib: 1000 passed / 0 failed
  - `perihub-core` integration: 13 バイナリ・66 passed / 0 failed
  - `perihub-mcp`: 13 passed / 0 failed（既存 12 + 追加 1）
- `cargo clippy -p perihub-core -p perihub-mcp --all-targets -- -D warnings`: パス。
- `cargo fmt --all -- --check`: パス。
- `cargo check -p perihub-app --target x86_64-pc-windows-gnu`: パス
  （Linux 上の zig cc によるクロスチェック。MSVC・実機ビルドは未検証）。

## 11. 上流 PeriHub v0.18.0 の取り込み（2026-12-24）

### 11.1 実施概要

- 取り込み元: `https://github.com/hex-dump/perihub` の `v0.16.0`〜`v0.18.0`（タグ `v0.18.0`）。
- 作業ブランチ: `mono/integration-v1`。作業前の HEAD は `139bf07`（上流 v0.15.0 `b03e825e` ベース）。
- 作業前に退避ブランチ `mono/backup-before-v018-merge` を作成した。
- `upstream` を fetch し、`v0.18.0` を `mono/integration-v1` へ通常 merge した（rebase なし）。
  本節も含めてマージコミットに含め、push はしていない。
- 既存の未追跡ファイル `FORK-SURVEY.md` は変更・削除していない。

### 11.2 取り込んだ上流変更の要点

- 新規デバイス・モデル: Attack Shark X11、複数の Razer / ASUS マウス、Logitech G304 X LIGHTSPEED、
  G316 X 75、Signature M650 L、G309、G915 X / G910、G512 / G610 / G810 / G910 Orion Spark / G915s、
  Corsair K60 RGB PRO TKL / HARPOON RGB / K70 MAX のライティング、EVision キーボード、Redragon K708 Pro、
  YJX の report f0、Razer Tartarus V2、SteelSeries Apex 9 TKL、Logitech Nano receiver / M325、
  Razer キーボードの実験的対応など。
- HID++ の改善: G502 X LIGHTSPEED の LIGHTSPEED レシーバー経由の保存をテスターの確認済みとして扱う変更、
  マクロ保存の安全化（読み切れないマクロがあるときの保存拒否、書き込み中の上書き防止、未書き込みセクターの
  バックアップ/復元扱い）、Undo のデバイス紐付け、G305 の保存間隔保持、マウスが LIGHTSPEED に切り替わった
  ときのアプリ別プロファイル再確認、Fn キー入替とホイール/ボタン設定の refresh（`RefreshedControls`）、
  レシーバー経由の読み取り/書き込みと transcript 周りの修正。
- アプリ・運用: 単一インスタンスの Flatpak ID 対応、デバイスロックの最大 30 秒待ち、`save_refreshed_controls`、
  サイトのブラウザツール/検索、CI の高速化、パッケージングと文書の更新。
- バージョンは workspace とアプリとも `0.18.0` になった。
- 上流のテスト追加により、Rust は core lib で +143 件、integration で +4 件、フロントエンドで +35 件の
  テストが増えた。

### 11.3 コンフリクトと解消方針

コンフリクトは 70 ファイル。内訳と方針は次のとおり。

1. **純粋なブランド表記だけの衝突（55 ファイル）**
   - 対象: `THIRD-PARTY-NOTICES.md`、`app/src-tauri/src/{flatpak,github,usb_record}.rs`、
     `app/src/lib/{api,credits,keyboardGeometry}.ts`、`app/src/lib/testReport.test.ts`、
     `app/src/pages/{LogitechDevice.test.ts,Mouse.svelte,Mouse.test.ts}`、
     `app/src/lib/i18n/locales/{de,en,es,fr,it,pl,pt-br,tr,zh}/{devices,dialogs,settings}.ts`、
     `crates/perihub-core/src/{corsair/device.rs,game_lighting/allow.rs,hidpp/controls.rs,hidpp/direct.rs,
     hidpp/mod.rs,hidpp/profile.rs,hidpp/receiver.rs,logitech.rs,mouse.rs,peripheral/asus.rs,
     peripheral/corsair_legacy_mouse.rs,peripheral/evision.rs,peripheral/razer_keyboard.rs,
     peripheral/razer_models.rs,peripheral/steelseries_apex.rs,peripheral/yjx.rs,replay/tests.rs}`。
   - 解消: 上流側の変更を採用し、その内容に `PeriHub` → `MonoHub` の置換を適用した。
     上流の新機能・新デバイスを保持しつつ、表示名を MonoHub に揃えるため。
2. **9 言語の `mouse.ts`（9 ファイル）**
   - 対象: `app/src/lib/i18n/locales/{de,en,es,fr,it,pl,pt-br,tr,zh}/mouse.ts`。
   - 解消: 上流側を採用して表示文を `MonoHub` にした。内部キー `mouse.blind.lastByPeriHub` は
     既存の localStorage/翻訳キー互換のため変更していない。
3. **`app/src/lib/testReport.ts`**
   - 解消: 上流側を採用し、表示上の `PeriHub` を `MonoHub` にした。GitHub の issue フォームと
     一致させる必要があるラベル `"What PeriHub saw"` は意図的にそのまま残した。
4. **手動で統合した 5 ファイル**
   - `app/src-tauri/src/main.rs`: 上流の 30 秒ロック待ち、`single_instance()`、`give_up()`、
     `save_refreshed_controls` を取り込んだ。MonoHub 側の updater プラグイン登録削除、
     `migration::migrate()`、`AppState.mcp_server` の保持と終了時 `shutdown()`、
     Ironclaw 設定と `watch_focus` 条件を維持した。ログ・コメントは `MonoHub` に揃えた。
   - `app/src-tauri/tauri.conf.json`: 上流の `version: "0.18.0"` を採用し、
     `productName: "MonoHub"`、`identifier: "com.namesk.monohub"`、`mainBinaryName: "MonoHub"`、
     `plugins.updater` なし、を維持した。
   - `crates/perihub-core/src/config.rs`: 上流の `lock_devices(within: Duration)` /
     `lock_in` を採用し、MonoHub の `McpConfig` / `IronclawConfig`、`config_dir()` の `monohub`、
     `perihub` からの設定コピーと読み取りフォールバック、関連テストを維持した。
   - `crates/perihub-core/src/corsair/mod.rs`: Ironclaw の許可リスト・`ironclaw_exchange`・
     テストを維持した。上流が `lighting_data` と固定の `LIGHTING_RESOURCE` を廃止して
     形式ごとの resource を使うようになったため、古い `lighting_data` は取り込まず、
     ログ用の `command_name` を `LIGHTING_HANDLE` 基準に合わせた。上流のテスト修正
     （`on` を使う）も採用した。
   - `crates/perihub-core/src/manager.rs`: Ironclaw の `ReceiverOpen` / listener / デバイス操作 /
     `release_ironclaw` / `resume_ironclaw` / レシーバー経由の接続を維持した。上流の
     `RefreshedControls`、`refresh_controls` / `take_refreshed_controls`、型付き close 判定、
     新しいフィールドを取り込み、衝突でずれた関数境界のブレースを整えた。ブランド表記は
     `MonoHub` にした。

コンフリクト解消後、当ブランチが以前 `PeriHub` → `MonoHub` に統一していた 250 ファイルには、
上流が追加した行にも同じブランド置換を適用した。これに加えて、上流が新しく追加した
`crates/perihub-core/src/peripheral/{attack_shark,mchose,sinowealth_keyboard,sinowealth_receiver}.rs`
（および tests）のユーザー向け文言、`manager.rs` の説明文、`app/src-tauri/src/commands.rs` の
新しいコメント、`app/src/pages/G300.test.ts` の新しい期待値も `MonoHub` に揃えた。
一方、次は意図的に `PeriHub` のまま残した。

- `crates/perihub-core/src/corsair/models.rs` の上流ドキュメントページ照合テストの期待値
  （`docs/protocols/corsair-bragi.md` は上流のまま PeriHub 表記）。
- 旧設定フォルダ・旧ログ・旧 USBPcap マーカー・旧 GameSense マーカー・Flatpak のアプリ ID・
  `PeriHubStartup` など、旧 PeriHub との互換のための識別子。
- GitHub issue フォームのラベル `"What PeriHub saw"` と、内部 i18n キー
  `mouse.blind.lastByPeriHub`。

### 11.4 テスト結果（取り込み前後の比較）

Linux のホストに `pkg-config` / `libudev-dev` と mingw の include が無かったため、検証には
ローカルの sysroot（`/home/kaname/sysroot`）の `pkg-config` / `libudev` / gcc と mingw gcc を使った。
プロジェクトの Cargo 設定は変更していない。

| 検証 | 取り込み前 | 取り込み後 |
| --- | --- | --- |
| `cargo test -p perihub-core -p perihub-mcp` | 1079 passed / 0 failed（core lib 1000、integration 13 バイナリ 66、MCP 13） | **1226 passed / 0 failed**（core lib 1143、integration 13 バイナリ 70、MCP 13） |
| `cargo clippy -p perihub-core -p perihub-mcp --all-targets -- -D warnings` | パス | パス |
| `cargo check -p perihub-app --target x86_64-pc-windows-gnu` | パス | パス |
| `cargo fmt --all -- --check` | 未計測 | パス |
| `cargo test -p perihub-cli`（追加確認） | 未計測 | 4 passed / 0 failed |
| `cd app && npm test -- --testTimeout=20000` | 799 passed / 0 failed（63 files） | **834 passed / 0 failed**（63 files） |
| `cd app && npm run check` | 未計測 | 0 errors / 0 warnings |
| `cd app && npm run build` | 未計測 | 成功 |

- 取り込み前の既定 5 秒 timeout の `npm test` は、高負荷時に i18n の placeholder テスト
  7 件が timeout した（9.3 に記載の既知の環境依存）。
  取り込み後は単独実行で既定 timeout でも 834 passed / 0 failed だった。
- Rust の回帰はなし。増加分は上流 v0.16.0〜v0.18.0 のテスト追加による。
- 必要な確認（MCP の再現テスト `the_server_keeps_listening_after_its_handle_is_dropped`、
  設定移行テスト、Ironclaw の backend/engine/keys/bragi テスト、上流の G502 X・マクロ保存・
  Undo 関連テスト）はすべて成功した。

### 11.5 自分たちの機能の維持確認

- **MonoHub 表記・識別子**: `tauri.conf.json` は `productName` / `mainBinaryName` が `MonoHub`、
  `identifier` が `com.namesk.monohub`、ウィンドウタイトルが `MonoHub`。UI i18n 9 言語・トレイ・
  About/Credits を検索し、表示用の `PeriHub` は 11.3 の意図した例外以外に残っていない。
  MCP の `SERVER_NAME` は `MonoHub`（`GET /health` と `initialize`）。
- **MCP サーバー**: `127.0.0.1:17677`、ツール 7 件
  （`get_status`, `get_battery`, `get_active_profile`, `switch_profile`, `get_dpi`, `set_dpi`,
  `list_profiles`）は不変。`AppState.mcp_server` に `HttpServer` を保持し、
  `RunEvent::Exit` で `shutdown()` する構造と再現テストを維持し、テストは成功。
- **Ironclaw 統合**: `crates/perihub-core/src/ironclaw/` の backend / bragi / engine / keys、
  Bragi 経路、モード維持ループ、MCP `get_status` を維持。manager・corsair の統合テストと
  Ironclaw 関連テストが全件成功。
- **設定移行**: `config_dir()` は `monohub`、旧 `perihub` からのコピーと読み取りフォールバック、
  WebView データ移行（`migration.rs`）を維持。移行テスト 2 件が成功。
- **updater 無効化**: `updates.rs` の `ENABLED = false`、各入口のゲート、
  `tauri.conf.json` の `plugins.updater` なし、`main.rs` のプラグイン登録なしを確認。
- **Windows CI**: `.github/workflows/windows-build.yml` は維持。artifact は
  `target/release/MonoHub.exe` を `monohub-windows` としてアップロードする設定のまま。
  Windows ターゲットの `cargo check` もパス。
