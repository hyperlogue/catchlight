<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <img src="assets/title.jpg" alt="Catchlight：2.5D キャラクターアニメーション。サンプルキャラクターの Lan" width="960">
  </a>
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <strong>日本語</strong>
</p>

# Catchlight

[![ライブデモ](https://img.shields.io/badge/ライブデモ-Lan%20に会う-1c6db5?style=for-the-badge)](https://catchlight.hyperlogue.tech/)
[![stars](https://img.shields.io/github/stars/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/stargazers)
[![discussions](https://img.shields.io/github/discussions/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/discussions)

**イラスト 1 枚から、動くキャラクターへ。** Catchlight は 2.5D
キャラクターアニメーションのためのオープンソースのスタックです。イラストをレイヤーに分け、変形するメッシュとしてリグを組み、髪の物理・表情・リップシンクを付けて、WebGPU、WebGL2、ネイティブの
Rust で再生します。

<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <picture>
      <source type="image/avif" srcset="assets/live.avif">
      <img src="assets/live.webp" alt="Catchlight のホームページの Lan：ポインターを目で追い、タップすると微笑み、驚き、リップシンクで話す" width="400">
    </picture>
  </a>
  <br>
  <a href="https://catchlight.hyperlogue.tech/"><strong>ブラウザで Lan に会う →</strong></a>
</p>

## 試してみる

インストールは不要です。どのデモもサンプルキャラクターの Lan を読み込みます。

| デモ | 内容 | リンク |
| --- | --- | --- |
| **Lan に会う** | ポインターを目で追い、タップに反応し、英語・中国語・日本語で話します。 | [ホームページを開く](https://catchlight.hyperlogue.tech/) |
| **エディター** | Lan のレイヤー、メッシュ、パラメーターを見て、ポーズを付けられます。 | [エディターを開く](https://catchlight.hyperlogue.tech/?demo=editor) |
| **フェイストラッキング** | カメラを通して、頭の向き・まばたき・肩の動きに追従します。 | [フェイストラッキングを試す](https://catchlight.hyperlogue.tech/?demo=face) |
| **リップシンク** | サンプル音声、手元の音声ファイル、マイクで口を動かせます。 | [リップシンクを試す](https://catchlight.hyperlogue.tech/?demo=lipsync) |

カメラの映像と音声はブラウザの外に出ません。

## 特長

### イラスト 1 枚からキャラクターを作る

イラストをエディターにドロップするか、**File › New Character from
Drawing…** を選びます。Nano Banana 3
がレイヤー分けを行い、口の形・閉じた目・頭の向きの参考画を描き、Catchlight
がメッシュ、頭と体の回転、髪の揺れ、まばたき、瞳のハイライト、21
種類の口形素を組み上げます。課金の前におおよその料金が表示され、生成後もすべてのレイヤーを編集できます。[See-through](https://github.com/shitagaki-lab/see-through)
の PSD など、手元のレイヤー分け済み素材も同じウィザードで開けます。

同じ手順をターミナルからも実行できます（ご自身の Gemini キーを使います）。

```sh
catchlight-editor split drawing.png -o layers/
catchlight-editor rig layers/ -o character.clm --gemini
```

<p align="center">
  <picture>
    <source type="image/avif" srcset="assets/hero.avif">
    <img src="assets/hero.webp" alt="Catchlight の 2.5D アニメーション：1 枚のイラストを 14 レイヤーに分け、30,529 頂点のメッシュで変形し、パラメーターで表情を動かす" width="840">
  </picture>
</p>

### 細部はエディターで

Catchlight Editor は macOS・Windows・Linux
向けのデスクトップアプリです。レイヤーツリーの閲覧、パラメーターと表情の調整、メッシュの編集、キーポイントの記録ができ、モデルの部位にレビューコメントを付けられます。

<p align="center">
  <img src="assets/editor-overview.png" alt="Catchlight Editor：構造ツリー、メッシュを重ねたキャンバス、キーポイントのドック、プロパティパネル" width="840">
</p>

### どんな声でもリップシンク

`startLipSync` は、マイク、通話、`<audio>` や `<video>`
要素の音からキャラクターの口を動かします。台本は不要です。27 KB
のニューラルモデルが音から直接口の形を予測し、遅延は約 50
ミリ秒、言語を問いません。

### コーディングエージェントのために

`catchlight-editor-cli`
は起動中のエディターを自動で見つけるので、エージェントはあなたが見ているモデルをそのまま編集します。モデルの編集（`edit-catchlight-model`）、イラスト
1
枚からのモデル作成（`catchlight-model-from-illustration`）、モデルの動画撮影（`film-with-catchlight-model`）の
3 つのスキルを同梱しています。

```sh
npx skills add hyperlogue/catchlight --skill edit-catchlight-model --global
```

### 商用でも自由に

ソフトウェアは MIT または Apache-2.0 です。Lan
と同梱の画像はすべて CC0
なので、製品・配信・ゲームに許可なくお使いいただけます。

## クイックスタート

### Web ページにキャラクターを置く

```sh
npm install @catchlight/player
```

```ts
import { Player, startLipSync } from '@catchlight/player';
import init, * as wasm from '@catchlight/player/wasm';

await init();
const file = await fetch('https://catchlight.hyperlogue.tech/models/lan.clm');
const player = await Player.create(wasm, canvas, await file.arrayBuffer(), {
  background: 'transparent',
});
player.setBlinking(true);
addEventListener('pointermove', (event) => {
  const box = canvas.getBoundingClientRect();
  player.lookAt(event.clientX - box.left, event.clientY - box.top);
});
button.onclick = () => startLipSync(player); // マイク
```

### エディターを入手する

[ダウンロードページ](https://catchlight.hyperlogue.tech/#download)から macOS・Windows・Linux
版を入手するか、ターミナルからインストールします。

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh  # macOS と Linux
irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex       # Windows
npm install -g @catchlight/editor @catchlight/editor-cli                                      # どの OS でも
```

npm パッケージと Rust クレートの使い分けは[英語版 README](README.md#what-to-use)をご覧ください。

## コミュニティ

- **作ったキャラクターを見せてください。**
  [Show and tell](https://github.com/hyperlogue/catchlight/discussions/categories/show-and-tell)
  に投稿された作品は README で紹介します。
- **質問と提案。** 質問は
  [Q&A](https://github.com/hyperlogue/catchlight/discussions/categories/q-a)、アイデアは
  [Ideas](https://github.com/hyperlogue/catchlight/discussions/categories/ideas)
  へ。日本語で大丈夫です。
- **バグ報告**は [Issues](https://github.com/hyperlogue/catchlight/issues) へお願いします。

## ライセンス

モデルと画像は [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/)、ソフトウェアは
MIT または Apache-2.0 のデュアルライセンスです。全文は[英語版 README](README.md#license)をご覧ください。
