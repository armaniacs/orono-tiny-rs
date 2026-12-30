# benchmarks.html v0.2.9 密ページ並列化セクション Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `site/benchmarks.html` に v0.2.9 の密ページ並列化を主張する専用セクションと比較グラフ・仕組み図を追加する。

**Architecture:** 既存の静的な `benchmarks.html` と `styles.css` に、HTML/CSS のみの新セクション `#dense-pages` を追加する。既存の `.bench` 表示アニメーションを複数セクションで動くよう `main.js` を修正し、追加の JS ライブラリは使わない。

**Tech Stack:** 静的 HTML / CSS / バニラ JS。検証は Python の HTML パーサと grep、`node --check`。

---

### Task 1: 新セクションの HTML と既存アニメーションの複数セクション対応

**Files:**
- Modify: `site/benchmarks.html`
- Modify: `site/main.js`

- [ ] **Step 1: `site/main.js` の `.bench` 監視を複数セクション対応にする**

`site/main.js` の末尾を次のコードに置き換える:

```js
// Benchmarks: grow the bars when each benchmark section enters the viewport.
const benches = document.querySelectorAll('.bench');
if (benches.length && 'IntersectionObserver' in window) {
  const observer = new IntersectionObserver(
    (entries) => {
      entries.forEach((entry) => {
        if (entry.isIntersecting) {
          entry.target.classList.add('is-visible');
          observer.unobserve(entry.target);
        }
      });
    },
    { threshold: 0.3 },
  );
  benches.forEach((bench) => observer.observe(bench));
} else {
  benches.forEach((bench) => bench.classList.add('is-visible'));
}
```

- [ ] **Step 2: `#dense-pages` セクションを `timeline-chart` の直後に挿入する**

`site/benchmarks.html` の `</section>`（`timeline-chart` の終わり）の直後、`<section class="section ort-compare" id="ort"` の前に、次の HTML を挿入する:

```html
    <section class="section bench dense-pages" id="dense-pages" aria-labelledby="dense-title">
      <div class="wrap">
        <p class="meta">v0.2.9 · Dense-page parallelism</p>
        <h2 id="dense-title">127 行の密なページを、<br>約 2 倍速く。</h2>
        <p class="lead">これまで 1 つの大きな認識バッチが <code>256 MiB</code> の inflight 予算を使い切り、密集したページの推論は直列化していました。v0.2.9 は、予算で直列化される同一形状のグループだけを、並列度ぶんのリクエストが予算に収まるよう分割します。同じ予算のまま 4 バッチを並列実行し、127 行ページではページ中央値が <strong>-48.7%</strong>、認識中央値が <strong>-62.1%</strong>、ピーク RSS も <strong>-18.1%</strong> になりました。</p>

        <div class="dense-stats" role="list" aria-label="127 行ページの v0.2.8 から v0.2.9 への変化">
          <article class="dense-stat" role="listitem">
            <p class="dense-stat-value">565.7 <span>ms</span></p>
            <p class="dense-stat-delta">-48.7% <span>· 約 1.95 倍速</span></p>
            <p class="dense-stat-label">ページ中央値（v0.2.8: 1102.8 ms）</p>
          </article>
          <article class="dense-stat" role="listitem">
            <p class="dense-stat-value">328.0 <span>ms</span></p>
            <p class="dense-stat-delta">-62.1% <span>· 約 2.64 倍速</span></p>
            <p class="dense-stat-label">認識中央値（v0.2.8: 865.1 ms）</p>
          </article>
          <article class="dense-stat" role="listitem">
            <p class="dense-stat-value">405.5 <span>MiB</span></p>
            <p class="dense-stat-delta">-18.1%</p>
            <p class="dense-stat-label">ピーク RSS（v0.2.8: 495.2 MiB）</p>
          </article>
        </div>

        <h3 class="dense-subhead">v0.2.8 → v0.2.9 の比較</h3>
        <div class="compare-bars" role="group" aria-label="127 行ページのページ時間・認識時間・ピーク RSS の比較バー">
          <div class="compare-group">
            <p class="compare-metric">ページ時間 <span>中央値</span></p>
            <div class="compare-rows">
              <div class="compare-row">
                <span class="compare-version">v0.2.8</span>
                <div class="compare-track"><div class="compare-fill compare-fill-base" style="--w: 100%"></div></div>
                <span class="compare-value">1102.8 ms</span>
              </div>
              <div class="compare-row">
                <span class="compare-version">v0.2.9</span>
                <div class="compare-track"><div class="compare-fill compare-fill-new" style="--w: 51.3%"></div></div>
                <span class="compare-value">565.7 ms <em>-48.7%</em></span>
              </div>
            </div>
          </div>
          <div class="compare-group">
            <p class="compare-metric">認識時間 <span>中央値</span></p>
            <div class="compare-rows">
              <div class="compare-row">
                <span class="compare-version">v0.2.8</span>
                <div class="compare-track"><div class="compare-fill compare-fill-base" style="--w: 100%"></div></div>
                <span class="compare-value">865.1 ms</span>
              </div>
              <div class="compare-row">
                <span class="compare-version">v0.2.9</span>
                <div class="compare-track"><div class="compare-fill compare-fill-new" style="--w: 37.9%"></div></div>
                <span class="compare-value">328.0 ms <em>-62.1%</em></span>
              </div>
            </div>
          </div>
          <div class="compare-group">
            <p class="compare-metric">ピーク RSS</p>
            <div class="compare-rows">
              <div class="compare-row">
                <span class="compare-version">v0.2.8</span>
                <div class="compare-track"><div class="compare-fill compare-fill-base" style="--w: 100%"></div></div>
                <span class="compare-value">495.2 MiB</span>
              </div>
              <div class="compare-row">
                <span class="compare-version">v0.2.9</span>
                <div class="compare-track"><div class="compare-fill compare-fill-new" style="--w: 81.9%"></div></div>
                <span class="compare-value">405.5 MiB <em>-18.1%</em></span>
              </div>
            </div>
          </div>
        </div>

        <div class="parallel-diagram" role="group" aria-label="v0.2.8 は 1 バッチで直列、v0.2.9 は 4 バッチで並列">
          <article class="parallel-pane">
            <p class="parallel-tag">v0.2.8</p>
            <h3>1 バッチに集約</h3>
            <p class="parallel-desc"><code>32 行 × 32 frames</code> の 1 リクエストが <code>256 MiB</code> の予算をほぼ使い切り、<code>inflight window = 1</code> で直列実行。</p>
            <div class="batch-stage" aria-hidden="true">
              <div class="batch-block batch-block-before">32 行 × 32 frames（1 リクエスト）</div>
            </div>
            <p class="parallel-meter">並列度 1 / 同時リクエスト 1</p>
          </article>

          <div class="parallel-arrow" aria-hidden="true">
            <span>同じ 256 MiB 予算のまま</span>
            <strong>4 並列へ</strong>
          </div>

          <article class="parallel-pane">
            <p class="parallel-tag">v0.2.9</p>
            <h3>8 行 × 4 バッチに分割</h3>
            <p class="parallel-desc"><code>32 行 × 32 frames</code> を <code>8 行</code> ずつ 4 バッチに分割し、4 リクエストが予算内で同時実行。</p>
            <div class="batch-stage batch-grid" aria-hidden="true">
              <div class="batch-block batch-block-after">8 行</div>
              <div class="batch-block batch-block-after">8 行</div>
              <div class="batch-block batch-block-after">8 行</div>
              <div class="batch-block batch-block-after">8 行</div>
            </div>
            <p class="parallel-meter">並列度 4 / 同時リクエスト 4</p>
          </article>
        </div>

        <p class="bench-note">検出時間は 237.4 → 238.9 ms（+0.6%）でほぼ不変、CER は 0.7489 のまま、127 行ページ 10/10・全 46 ページで出力が一致しました。すでに並列実行できているグループと小さい混在長グループは従来のバッチ構成を維持しています。合成 10 頁は -0.5%、32 行ページは -1.6% とほぼ横ばいで、密なページほど効きます。対象は <code>long_lines/set127_10</code>（127 行 × 10 頁、<code>--warmup 1 --runs 1</code>・3 ラウンド中央値）。詳細は <a href="https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-30-release-comparison-0.2.9.md">0.2.9 リリース比較</a> と <a href="https://github.com/armaniacs/orono-tiny-rs/blob/main/pbi/2026-12-30-00-backlog-rust-engineering-round.md">改善ラウンド台帳</a>。</p>
      </div>
    </section>
```

- [ ] **Step 3: HTML 構文と要素の存在を確認する**

Run:

```sh
python3 - <<'PY'
from html.parser import HTMLParser
from pathlib import Path
class P(HTMLParser):
    def error(self, message):
        raise RuntimeError(message)
text = Path('site/benchmarks.html').read_text()
P().feed(text)
for needle in ['id="dense-pages"', '127 行の密なページを、', '約 2 倍速く', 'compare-fill-new', '並列度 4 / 同時リクエスト 4']:
    assert needle in text, needle
print('html ok')
PY
node --check site/main.js
```

Expected: `html ok` と `node --check` が無出力で成功。

- [ ] **Step 4: Commit**

```sh
git add site/benchmarks.html site/main.js
git commit -m "docs(site): benchmarks に v0.2.9 の密ページ並列化セクションを追加"
```

### Task 2: 専用 CSS の追加

**Files:**
- Modify: `site/styles.css`

- [ ] **Step 1: `.dense-pages` 系のスタイルを追加する**

`site/styles.css` の `/* Version history page */` の直前に追加する:

```css
/* Dense-page parallelism (v0.2.9) */

.dense-pages {
  border-top: 1px solid rgba(244, 241, 233, 0.16);
}

.dense-stats {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 1px;
  margin-top: clamp(2rem, 4vw, 3rem);
  background: rgba(244, 241, 233, 0.18);
  border: 1px solid rgba(244, 241, 233, 0.18);
}

.dense-stat {
  padding: clamp(1.1rem, 2.6vw, 1.9rem);
  background: #1c1f21;
}

.dense-stat-value {
  margin: 0;
  color: #f6f3ea;
  font-family: var(--serif);
  font-size: clamp(2rem, 4vw, 3.1rem);
  font-weight: 700;
  line-height: 1.05;
  font-variant-numeric: tabular-nums;
}

.dense-stat-value span {
  margin-left: 0.2em;
  color: var(--on-ink-soft);
  font-family: var(--sans);
  font-size: 0.38em;
  font-weight: 500;
}

.dense-stat-delta {
  margin-top: 0.45rem;
  color: var(--accent-bright);
  font-family: var(--mono);
  font-size: 0.95rem;
  font-variant-numeric: tabular-nums;
}

.dense-stat-delta span {
  color: var(--on-ink-soft);
}

.dense-stat-label {
  margin-top: 0.65rem;
  color: var(--on-ink-soft);
  font-size: var(--fs-sm);
  line-height: 1.6;
}

.dense-subhead {
  margin-top: clamp(2.5rem, 5vw, 4rem);
  color: #f6f3ea;
  font-size: clamp(1.25rem, 2vw, 1.6rem);
}

.compare-bars {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 1px;
  margin-top: 1.25rem;
  background: rgba(244, 241, 233, 0.18);
  border: 1px solid rgba(244, 241, 233, 0.18);
}

.compare-group {
  padding: clamp(1rem, 2.4vw, 1.6rem);
  background: #1c1f21;
}

.compare-metric {
  color: #f6f3ea;
  font-weight: 700;
}

.compare-metric span {
  color: var(--on-ink-soft);
  font-size: 0.85em;
  font-weight: 400;
}

.compare-rows {
  display: grid;
  gap: 0.65rem;
  margin-top: 1rem;
}

.compare-row {
  display: grid;
  grid-template-columns: 3.9rem minmax(0, 1fr) auto;
  align-items: center;
  gap: 0.55rem;
}

.compare-version {
  color: var(--on-ink-soft);
  font-family: var(--mono);
  font-size: 0.78rem;
}

.compare-track {
  height: 10px;
  background: rgba(244, 241, 233, 0.12);
}

.compare-fill {
  width: var(--w);
  height: 100%;
  transform: scaleX(0);
  transform-origin: left;
  transition: transform 800ms var(--ease);
}

.compare-fill-base {
  background: color-mix(in srgb, var(--on-ink) 42%, transparent);
}

.compare-fill-new {
  background: var(--accent-bright);
}

.bench.is-visible .compare-fill {
  transform: scaleX(1);
}

.compare-value {
  color: var(--on-ink);
  font-family: var(--mono);
  font-size: 0.78rem;
  font-variant-numeric: tabular-nums;
  text-align: right;
  white-space: nowrap;
}

.compare-value em {
  margin-left: 0.35em;
  color: var(--accent-bright);
  font-style: normal;
}

.parallel-diagram {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
  gap: clamp(1rem, 2.5vw, 2rem);
  align-items: stretch;
  margin-top: clamp(2.5rem, 5vw, 4rem);
}

.parallel-pane {
  padding: clamp(1.1rem, 2.5vw, 1.75rem);
  background: #1c1f21;
  border: 1px solid rgba(244, 241, 233, 0.16);
}

.parallel-tag {
  color: var(--on-ink-soft);
  font-family: var(--mono);
  font-size: var(--fs-sm);
}

.parallel-pane h3 {
  margin-top: 0.35rem;
  color: #f6f3ea;
  font-size: clamp(1.2rem, 2vw, 1.55rem);
}

.parallel-desc {
  margin-top: 0.6rem;
  color: var(--on-ink-soft);
  font-size: var(--fs-sm);
  line-height: 1.7;
}

.parallel-desc code {
  color: var(--on-ink);
}

.batch-stage {
  display: grid;
  gap: 0.45rem;
  margin-top: 1.1rem;
}

.batch-grid {
  grid-template-columns: repeat(4, minmax(0, 1fr));
}

.batch-block {
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 0.55rem 0.7rem;
  font-family: var(--mono);
  font-size: 0.78rem;
  text-align: center;
}

.batch-block-before {
  justify-content: flex-start;
  width: 100%;
  background: color-mix(in srgb, var(--on-ink) 22%, transparent);
  border-left: 3px solid var(--on-ink-soft);
  color: var(--on-ink);
}

.batch-block-after {
  background: var(--accent-bright);
  color: var(--ink);
  font-weight: 700;
}

.parallel-meter {
  margin-top: 0.75rem;
  color: var(--accent-bright);
  font-family: var(--mono);
  font-size: 0.78rem;
}

.parallel-arrow {
  display: flex;
  flex-direction: column;
  justify-content: center;
  align-items: center;
  gap: 0.35rem;
  max-width: 11rem;
  color: var(--on-ink-soft);
  font-size: var(--fs-sm);
  text-align: center;
}

.parallel-arrow strong {
  color: var(--accent-bright);
  font-size: 1.05rem;
}

.parallel-arrow::after {
  content: "→";
  color: var(--accent-bright);
  font-family: var(--serif);
  font-size: 2rem;
  line-height: 1;
}

@media (prefers-reduced-motion: reduce) {
  .compare-fill {
    transform: none;
    transition: none;
  }
}

```

- [ ] **Step 2: レスポンシブ規則を既存の media query に追加する**

`site/styles.css` の `@media (max-width: 900px)` ブロック（`.accuracy-grid { grid-template-columns: 1fr; }` があるもの）に次を追加する:

```css
  .dense-stats,
  .compare-bars {
    grid-template-columns: 1fr;
  }

  .parallel-diagram {
    grid-template-columns: 1fr;
  }

  .parallel-arrow {
    max-width: none;
  }

  .parallel-arrow::after {
    content: "↓";
  }
```

`@media (max-width: 640px)` ブロック（`.history-bars` の規則があるもの）に次を追加する:

```css
  .compare-row {
    grid-template-columns: 3.4rem minmax(0, 1fr);
  }

  .compare-value {
    grid-column: 2;
    text-align: left;
  }

  .batch-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
```

- [ ] **Step 3: CSS の構文を確認する**

Run:

```sh
python3 - <<'PY'
from pathlib import Path
css = Path('site/styles.css').read_text()
assert css.count('{') == css.count('}'), (css.count('{'), css.count('}'))
for needle in ['.dense-pages', '.compare-fill-new', '.parallel-diagram', 'prefers-reduced-motion']:
    assert needle in css, needle
print('css ok')
PY
```

Expected: `css ok`

- [ ] **Step 4: Commit**

```sh
git add site/styles.css
git commit -m "docs(site): 密ページ並列化セクションのスタイルを追加"
```

### Task 3: v0.2.9 カードと index からの導線

**Files:**
- Modify: `site/benchmarks.html`
- Modify: `site/index.html`

- [ ] **Step 1: v0.2.9 バージョンカードのリンクに新セクションへの導線を追加する**

`site/benchmarks.html` の v0.2.9 バージョンカードにある

```html
<p class="version-links"><a href="https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-30-release-comparison-0.2.9.md">0.2.9 リリース比較</a><a href="https://github.com/armaniacs/orono-tiny-rs/blob/main/pbi/2026-12-30-00-backlog-rust-engineering-round.md">改善ラウンド台帳</a></p>
```

を次に置き換える:

```html
<p class="version-links"><a href="#dense-pages">127 行ページの並列化を見る</a><a href="https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-30-release-comparison-0.2.9.md">0.2.9 リリース比較</a><a href="https://github.com/armaniacs/orono-tiny-rs/blob/main/pbi/2026-12-30-00-backlog-rust-engineering-round.md">改善ラウンド台帳</a></p>
```

- [ ] **Step 2: `site/index.html` の実測節から新セクションへリンクする**

`site/index.html` の 127 行ページの行:

```html
              <tr><th scope="row">127 行ページ（参考）</th><td>565.7 ms</td><td>v0.2.8 1102.8 ms から -48.7%、認識中央値 -62.1%</td></tr>
```

を次に置き換える:

```html
              <tr><th scope="row">127 行ページ（参考）</th><td>565.7 ms</td><td>v0.2.8 1102.8 ms から -48.7%、認識中央値 -62.1%。<a href="benchmarks.html#dense-pages">並列化の比較と仕組み</a></td></tr>
```

- [ ] **Step 3: リンクと数値の整合を確認する**

Run:

```sh
python3 - <<'PY'
from pathlib import Path
html = Path('site/benchmarks.html').read_text()
index = Path('site/index.html').read_text()
assert 'href="#dense-pages"' in html
assert '2026-12-30-00-backlog-rust-engineering-round.md' in html
assert 'benchmarks.html#dense-pages' in index
assert '2026-12-30-release-comparison-0.2.9.md' in html
print('links ok')
PY
```

Expected: `links ok`

- [ ] **Step 4: Commit**

```sh
git add site/benchmarks.html site/index.html
git commit -m "docs(site): v0.2.9 の密ページ並列化セクションへ導線を追加"
```

### Task 4: 全体検証

**Files:**
- Verify: `site/benchmarks.html`, `site/index.html`, `site/styles.css`, `site/main.js`

- [ ] **Step 1: HTML / JS / CSS の静的チェックと数値突き合わせを実行する**

Run:

```sh
python3 - <<'PY'
from html.parser import HTMLParser
from pathlib import Path
class P(HTMLParser):
    def error(self, message):
        raise RuntimeError(message)
for name in ['site/benchmarks.html', 'site/index.html']:
    P().feed(Path(name).read_text())
html = Path('site/benchmarks.html').read_text()
for needle in [
    'id="dense-pages"',
    '127 行の密なページを、',
    '1102.8', '565.7', '-48.7%',
    '865.1', '328.0', '-62.1%',
    '495.2', '405.5', '-18.1%',
    '--w: 51.3%', '--w: 37.9%', '--w: 81.9%',
    '並列度 1 / 同時リクエスト 1',
    '並列度 4 / 同時リクエスト 4',
]:
    assert needle in html, needle
print('content ok')
PY
node --check site/main.js
git diff --check
```

Expected: `content ok`、`node --check` と `git diff --check` が成功。

- [ ] **Step 2: 変更ファイル一覧を確認してコミット状態を確認する**

Run:

```sh
git status --short
git log --oneline -4
```

Expected: 作業ツリーが clean で、Task 1〜3 のコミットが並んでいる（spec と plan のコミットを含めるとさらに前）。

- [ ] **Step 3: ローカルで静的サーバを起動して表示確認する**

Run:

```sh
python3 -m http.server 8765 --directory site
```

ブラウザで `http://localhost:8765/benchmarks.html#dense-pages` を開き、次を確認する:
- 新セクションが履歴グラフと ort 比較の間に表示される
- 3 枚の数値カード、3 指標の対比バー、左右 2 ペインの仕組み図が崩れていない
- モバイル幅（幅 640px 以下）で 1 列に積まれ、図の矢印が下向きになる
- 既存の合成 10 頁の履歴グラフと ort 比較の内容が変わっていない
