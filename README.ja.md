<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <img src="assets/title.jpg" alt="Catchlight：2.5D キャラクターアニメーション" width="960">
  </a>
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <strong>日本語</strong>
</p>

# Catchlight

[![ライブデモ](https://img.shields.io/badge/ライブデモ-試してみる-1c6db5?style=for-the-badge)](https://catchlight.hyperlogue.tech/)
[![stars](https://img.shields.io/github/stars/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/stargazers)
[![discussions](https://img.shields.io/github/discussions/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/discussions)

**1 枚のイラストから、生き生きと動く 2.5D キャラクターへ。** Catchlight はオープンソースの 2.5D キャラクターアニメーションツールキットです。イラストを自分の AI コーディングエージェントに渡し、あなたが方向を示します。エージェントがイラストをレイヤーに分け、変形するメッシュとしてリグを組み、髪の揺れ・表情・リップシンクを付けて、その成果をラウンドごとのレビュー用クリップで見せ、あなたはそこにコメントします。キャラクターはブラウザ（WebGPU / WebGL2）やネイティブの Rust で滑らかに再生できます。

<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <picture>
      <source type="image/avif" srcset="assets/live.avif">
      <img src="assets/live.webp" alt="Catchlight ホームページのサンプルキャラクターがカーソルを目で追い、クリックすると微笑んだり驚いたりし、リップシンクで話します" width="400">
    </picture>
  </a>
  <br>
  <a href="https://catchlight.hyperlogue.tech/"><strong>ブラウザでデモを試す →</strong></a>
</p>

## 試してみる

インストールは不要です。どのデモもブラウザ上でそのまま動きます。

| デモ | 内容 | リンク |
| --- | --- | --- |
| **キャラクターと遊ぶ** | カーソルを目で追い、クリックやタップに反応して、英語・中国語・日本語で話します。 | [ホームページを開く](https://catchlight.hyperlogue.tech/) |
| **エディター** | 実際の制作セッションを再生します。エージェントがラウンドごとにレビュー用クリップを出し、人がコメント・選択・承認します。一時停止すれば自分で操作できます。 | [エディターを開く](https://catchlight.hyperlogue.tech/?demo=editor) |
| **フェイストラッキング** | Web カメラで頭の動き・まばたき・肩の傾きをリアルタイムに反映します。 | [フェイストラッキングを試す](https://catchlight.hyperlogue.tech/?demo=face) |
| **リップシンク** | サンプル音声、手元の音声ファイル、マイク入力に合わせて口の動きを同期します。 | [リップシンクを試す](https://catchlight.hyperlogue.tech/?demo=lipsync) |
| **灯台カフェ** | 眠る猫から港へピントを移したり、カメラを動かしたりできます。シーンとキャラクターのモデルもダウンロードできます。 | [シーンを試す](https://catchlight.hyperlogue.tech/?demo=scene) |

フェイストラッキングとリップシンクでは、カメラ映像やマイク音声をブラウザ内で処理します。

## 特長

### 1 枚のイラストからリグ済みキャラクターを作成

イラストをエディターにドラッグ＆ドロップするか、**File › New Character from Drawing…** を選びます。Nano Banana 3 がレイヤー分けと口の形・閉じた目・顔の向きの参考画を生成し、Catchlight がメッシュ、頭や体の回転、髪の揺れ、まばたき、瞳のハイライト、21 種類の口形素を自動で組み上げます。実行前に費用の目安を確認でき、生成後もすべてのレイヤーを自由に編集できます。[See-through](https://github.com/shitagaki-lab/see-through) の PSD など、すでにレイヤー分けされた素材も同じウィザードから読み込めます。

以下のコマンドはご自身の Gemini API キーを使い、レイヤー分けに 2 回、参考画の生成に最大 3 回の有料リクエストを送信します。出力は単体の `.clm` モデルです。

```sh
catchlight-editor config set-key --gemini
catchlight-editor split drawing.png -o layers/
catchlight-editor rig layers/ -o character.clm --gemini
```

<p align="center">
  <picture>
    <source type="image/avif" srcset="assets/hero.avif">
    <img src="assets/hero.webp" alt="Catchlight の 2.5D アニメーション：1 枚のイラストを 14 レイヤーに分け、30,529 頂点のメッシュで変形し、パラメーターで表情を動かす" width="840">
  </picture>
</p>

### 細部まで作り込めるデスクトップエディター

Catchlight Editor は macOS・Windows・Linux 向けのネイティブアプリです。レイヤーツリーの確認、パラメーターや表情の調整、メッシュの編集、キーポイントの記録ができるほか、モデルの各部位にレビューコメントをピン留めして残せます。

<p align="center">
  <img src="assets/editor-overview.png" alt="Catchlight Editor：構造ツリー、メッシュを重ねたキャンバス、キーポイントのドック、プロパティパネル" width="840">
</p>

### どんな声にも対応するリアルタイムリップシンク

`startLipSync` は、マイク入力、通話音声、`<audio>` や `<video>` 要素から直接キャラクターの口を動かします。台本や文字起こしは不要です。27 KB の軽量なニューラルモデルが音声から口の形を直接予測し、約 50 ミリ秒の低遅延であらゆる言語に対応します。

### AI コーディングエージェントとの連携

`catchlight-editor-cli` は起動中のエディターに自動で接続するため、画面で開いているモデルをエージェントがそのまま編集できます。イラストからキャラクターを作り、あなたがコメントするレビュークリップで仕上げていくスキル（`author-catchlight-character`）と、モデルの動画書き出し（`film-with-catchlight-model`）の 2 つのスキルを同梱しています。

```sh
npx skills add hyperlogue/catchlight --skill author-catchlight-character --global
```

### オープンソース

ソフトウェアは MIT / Apache-2.0 のデュアルライセンスです。モデルと画像は個別の指定がない限り CC0 です。

## クイックスタート

### Web ページにキャラクターを置く

```sh
npm install @catchlight/player
```

モデルを `/models/character.clm` に配置するか、以下の URL を変更してください。

```html
<canvas style="width: 400px; height: 500px"></canvas>
<button type="button" aria-pressed="false">マイク</button>
```

```ts
import { Player, startLipSync, type LipSync } from '@catchlight/player';
import init, * as wasm from '@catchlight/player/wasm';

await init();
const canvas = document.querySelector('canvas')!;
const button = document.querySelector('button')!;
const file = await fetch('/models/character.clm');
const player = await Player.create(wasm, canvas, await file.arrayBuffer(), {
  background: 'transparent',
});
player.setBlinking(true);
addEventListener('pointermove', (event) => {
  const box = canvas.getBoundingClientRect();
  player.lookAt(event.clientX - box.left, event.clientY - box.top);
});
let sync: LipSync | undefined;
button.onclick = async () => {
  button.disabled = true;
  try {
    if (sync) {
      sync.stop();
      sync = undefined;
    } else {
      sync = await startLipSync(player);
    }
    button.setAttribute('aria-pressed', String(!!sync));
  } finally {
    button.disabled = false;
  }
};
```

### エディターを入手する

[ダウンロードページ](https://catchlight.hyperlogue.tech/#download)から macOS・Windows・Linux 版を入手するか、ターミナルからインストールしてください。

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh  # macOS と Linux
irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex       # Windows
npm install -g @catchlight/editor @catchlight/editor-cli                                      # macOS/Linux は x64・arm64、Windows は x64
```

`catchlight-editor character.clp` でプロジェクトを開くと、変更が自動保存されます。`.clm` モデルは読み取り専用で開きます。編集するには **Edit a copy** を選び、新しい `.clp` ファイルに保存します。再生用には `.clm` を書き出します。

各 npm パッケージと Rust クレートの使い分けは[英語版 README](README.md#what-to-use)をご覧ください。

## コミュニティ

- **作ったキャラクターをシェアしよう。** [Show and tell](https://github.com/hyperlogue/catchlight/discussions/categories/show-and-tell) に投稿いただいた作品は、README でも紹介しています。
- **質問・アイデア。** 質問は [Q&A](https://github.com/hyperlogue/catchlight/discussions/categories/q-a)、機能アイデアは [Ideas](https://github.com/hyperlogue/catchlight/discussions/categories/ideas) へどうぞ。日本語でお気軽に投稿できます。
- **バグ報告。** 不具合を見つけたら [Issues](https://github.com/hyperlogue/catchlight/issues) からお知らせください。

## ライセンス

モデルと画像は個別の指定がない限り [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/)、ソフトウェアは MIT / Apache-2.0 のデュアルライセンスです。全文は[英語版 README](README.md#license)をご覧ください。
