# BMZ Player から使っている部品

出どころ: https://github.com/hyrorre/bmz-player のコミット 2692c5bb（0.5.6、2026-12-22）、GPL-3.0-only

- `bmz-core`・`bmz-chart`・`bmz-song-resource`: 元のまま。`Cargo.toml` だけ、単独で使えるよう書き直した。
- `bmz-judge`: 元にはないまとまり。`bmz-gameplay` の `judge`・`rule.rs`・`score.rs` の一部と、
  `bmz-player` の配置の入れ替え（`arrange`）、乱数（`JavaRandom`）を取り出した。
  - `src/play.rs` と `src/arrange/mod.rs` の `apply` は、このツールのために書いた。
  - 取り除いたもの: 元の自動テスト、音・画面・入力につながる部分。
