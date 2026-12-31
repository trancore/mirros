# mirrors

※ このアプリはバイブコーディングによって作成されています。

Windows 11の画面やウィンドウを、同じ家庭内LANのAndroidのChromeまたはFirefoxに映すアプリです。Windowsにデスクトップアプリを入れ、Androidはブラウザから視聴します。

## 初回設定

1. ルーターでWindows PCのIPv4アドレスをDHCP予約し、Windowsで家庭内ネットワークのプロファイルを「プライベート」にします。
2. Windowsでmirrorsのインストーラーを実行します。インストーラーがアプリ用のTCP 8443受信規則を登録します。許可されるのはプライベートプロファイルの同じサブネットです。
3. mirrorsでネットワークを選択し、「LAN接続を開始」を押します。「CA証明書を保存」で書き出した `mirrors-ca.cer` を、USBなどでAndroidへ移します。
4. Androidの設定で「暗号化と認証情報」から「証明書のインストール」「CA証明書」を選び、自分のWindowsアプリから書き出したファイルを登録します。設定名は機種によって異なります。
5. Windowsで「登録用QRコードを発行」を押し、Androidで2分以内に読み取り、視聴に使うChromeまたはFirefoxで開きます。ブラウザごとに承認が必要です。両方に表示された確認番号を見比べ、Windowsで承認します。ブラウザのメニューから視聴ページをホーム画面に追加できます。
6. Windowsで画質を選び、「共有する画面を選ぶ」から対象を選びます。

次回は、Windowsでmirrorsの視聴ページを開いて画面共有を開始し、Androidのショートカットをタップします。ブラウザのデータを削除した場合や認証の有効期限が切れた場合は、QRコードで再登録します。

### Firefoxで視聴する

Androidに `mirrors-ca.cer` をCA証明書として登録します。Firefoxで証明書の警告が表示される場合は、Androidに追加したCAを信頼する「サードパーティのCA証明書を使用」を有効にします。Firefoxのバージョンによっては詳細設定にあり、旧版では「Firefoxについて」でロゴを複数回タップすると表示される「Secret Settings」にあります。警告が消えたら、Windowsで新しいQRコードを発行してFirefoxで開きます。[Mozillaの設定に関する記録](https://bugzilla.mozilla.org/show_bug.cgi?id=2090777)

### 接続や登録を解除する

- 「共有を停止」で映像を停止します。「接続を閉じる」でLANの待ち受けも終了します。
- スマホを紛失した場合は「承認済みブラウザ」から該当する登録を解除します。
- 利用をやめたときやPCの初期化後は、Androidのユーザー証明書から、このアプリ用に登録したCAを削除します。
- Windowsのプライベートネットワークが見つからない場合は、PCとスマホが同じ家庭内LANにいることを確認します。ゲストWi-Fiでは端末同士が通信できない場合があります。

標準は長辺1280ピクセル・上限30fpsです。速い動きを映すときは「なめらか」を選ぶと、同じ解像度で上限が60fpsになります。60fpsで映像が途切れる場合は、長辺960ピクセル・上限60fpsの「軽量」を試せます。「低速Wi-Fi」は同じ解像度で上限20fpsです。実際の転送・表示速度はPC、スマホ、Wi-Fiに依存します。視聴中の下部に実際に読み込まれたフレーム数の目安が出ます。スマホを横向きにすると、配信を維持したまま映像が横長の表示領域に合わせて拡大されます。「全画面」でブラウザの操作欄を隠せます。視聴ページの操作表示は、再生中に約3秒操作しないと消え、画面をタップすると戻ります。WindowsとAndroidのテーマは、それぞれの画面で変更できます。

## 開発

`apps/desktop` はTauri管理画面、`apps/viewer` はAndroid向け視聴画面、`crates/lan` は登録処理とHTTPS配信です。

```sh
pnpm install --frozen-lockfile
pnpm check
pnpm test
pnpm build
cargo test --locked
```

HTTPSの統合テストはループバック上の一時ポートを使用します。Windowsの開発・配布にはRustのMSVCターゲット、Visual Studio Build ToolsのC++ワークロード、WebView2が必要です。Windowsから次のコマンドを実行します。

```powershell
pnpm --filter @mirrors/desktop tauri dev
pnpm bundle:windows
```

開発時に実機から視聴するときは、管理者権限で開発用の `mirrors.exe` を対象とする受信規則を設定します。配布用にはTauriのNSISインストーラーを使います。

### 実機の受け入れ確認

- Windows 11とAndroidのChrome・Firefoxで、証明書警告なしの接続、QR承認、ホーム画面からの再接続を確認する。
- 未承認の別端末、携帯回線、Windowsのパブリックプロファイルでは映像を取得できないことを確認する。
- 登録解除、画面共有停止、共有ウィンドウを閉じる操作、Windowsのロック・スリープで、視聴画面から映像が消えることを確認する。
- 標準と「なめらか」でそれぞれ動き続ける画面を30秒表示し、視聴画面のfpsを記録する。PC上のストップウォッチを共有し、PCとAndroidを同時に撮影して表示の時間差を測る。PC、Android、Chrome、Wi-Fiの条件を測定結果に添える。

## ブランチとリリース

通常の作業は最新の `dev` から作業ブランチを作成し、`dev` を対象とする PR で取り込みます。

リリースする際は `apps/desktop/src-tauri` の `tauri.conf.json` と `Cargo.toml` のバージョンをそろえ、更新された `Cargo.lock` と一緒に `dev` に取り込みます。`dev` から `main` への PR がマージされると、GitHub Actions がマージ後のコミットをテストし、Windows 11 x64 用の未署名 NSIS インストーラーを GitHub Releases の `v<バージョン>` に公開します。バージョンはリリースごとに更新してください。
