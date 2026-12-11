# Security Policy

## モデル整合性の方針

- `orono-tiny-rs` は外部から取得するモデルファイル（`koume_int8_light.onnx`、`kibinago_v_int8.onnx`、`kibinago_h_int8.onnx`、`vocab.json`）に対し、公式マニフェストの固定 SHA-256 ダイジェスト検証を既定で有効にします。
- 任意の `download` feature を利用する場合も、Hugging Face の固定リビジョンからのみ取得し、SHA-256 検証成功後にアトミック配置を行います。
- 信頼できないソース由来のモデルで `verify_sha256 = false` を設定することは推奨しません。

## 脆弱性の報告

セキュリティ上の問題（パストラバーサル、キャッシュ破壊、不正 ONNX/画像によるパニックや過剰メモリ確保、依存クレートの脆弱性等）を発見した場合は、公開 Issue ではなく GitHub Security Advisories（Private Vulnerability Reporting）を通じて報告してください。

報告には以下の情報を含めていただけると調査がスムーズです。

- 影響を受けるバージョンまたはコミットハッシュ
- 有効にしていた Cargo feature（例: `default`、`ort`、`download`）
- 再現手順または最小の再現入力（個人情報を含まないもの）
- 想定される影響範囲
