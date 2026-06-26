# Image2MP4

Tauri v2 + React の画像フォルダ MP4 変換GUIです。

この版はリリース候補（RC1）です。ドラッグ＆ドロップはv1.0.0では未対応です。FFmpegは自動取得せず、`ffmpeg.exe` または `ffmpeg` のパスをGUIで指定して使います。

## 機能

- BMP / PNG / JPG / JPEG 読み込み
- 入力フォルダ選択（参照ボタン）
- 出力ファイル指定
- 入力フォルダ直下の `<フォルダ名>.mp4` を初期値に設定
- 出力先はGUIで変更可能
- 並び順
  - ファイル名
  - 更新日時
  - 作成日時（Windows）
- FPS指定
- コーデック選択
  - `mpeg4`: Pythonの `cv2.VideoWriter_fourcc(*"mp4v")` に近い既定値
  - `libx264`: H.264
- 品質指定
  - `1（最高画質）` ～ `5（高速）`
  - `mpeg4`: `-q:v` として使用。小さいほど高画質
  - `libx264`: `-crf` に換算して使用
- 進捗、ETA、経過時間、完了後の変換時間表示
- キャンセル
- 完了後の再生
- 完了後の出力フォルダを開く
- FFmpegパス、入力フォルダ、出力ファイル、FPS、並び順、コーデック、品質をブラウザlocalStorageへ保存
- Vite watch polling対応（X:ドライブ等のwatchエラー対策）

## Windows 開発手順

```powershell
npm install
cargo tauri dev
```

FFmpegがPATHに無い場合は、GUIの「FFmpeg実行ファイル」で `ffmpeg.exe` を指定してください。

確認:

```powershell
where ffmpeg
ffmpeg -version
```

## Linux 開発手順

```bash
npm install
cargo tauri dev
```

FFmpegがPATHに無い場合は、GUIの「FFmpeg実行ファイル」で `ffmpeg` の絶対パスを指定してください。

確認:

```bash
which ffmpeg
ffmpeg -version
```

## 変換仕様

内部ではFFmpeg concat demuxer用の一時リストを生成し、ソート順を保ったまま変換します。画像サイズが異なる場合は、先頭画像サイズにリサイズします。縦横が奇数の場合は偶数に丸めます。

標準コマンド相当:

```bash
ffmpeg -f concat -safe 0 -i frames.txt -vf scale=<w>:<h>,fps=<fps>,format=yuv420p -c:v mpeg4 -q:v 3 -movflags +faststart output.mp4
```

## GitHub公開時の扱い

このリポジトリにはFFmpegバイナリを含めません。開発時はGUIからFFmpegパスを指定してください。

将来的にGitHub Releases向けには、CIでFFmpegを取得して成果物へ同梱する方式、または初回起動時に明示的な進捗とタイムアウト付きで取得する方式を追加できます。

## RC1の主な修正

- 初期ウィンドウサイズを1360x980へ拡大
- 最小ウィンドウサイズを1200x900へ拡大
- FFmpeg、入力、出力パスの表示崩れを軽減
- 完了パネルを簡潔化
- ETAは変換中のみ表示
- 完了後は変換時間のみ表示
- 「再生」ボタンを維持
- 「フォルダを開く」ボタンを追加
- FPS候補を追加
- 品質を選択式へ変更
- 並び順の初期値はファイル名
