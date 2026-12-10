<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <img src="assets/title.jpg" alt="Catchlight：2.5D 角色动画，示例角色 Lan" width="960">
  </a>
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <strong>简体中文</strong> ·
  <a href="README.ja.md">日本語</a>
</p>

# Catchlight

[![在线演示](https://img.shields.io/badge/在线演示-认识%20Lan-1c6db5?style=for-the-badge)](https://catchlight.hyperlogue.tech/)
[![stars](https://img.shields.io/github/stars/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/stargazers)
[![discussions](https://img.shields.io/github/discussions/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/discussions)

**一张立绘进，一个会动的角色出。** Catchlight 是开源的 2.5D
角色动画技术栈：把一张插画拆成图层，绑定成可形变的网格，带上头发物理、表情和口型同步，然后在
WebGPU、WebGL2 和原生 Rust 上播放。

<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <picture>
      <source type="image/avif" srcset="assets/live.avif">
      <img src="assets/live.webp" alt="Catchlight 首页上的 Lan：视线跟随指针，被点到会笑，会惊讶，还会开口说话" width="400">
    </picture>
  </a>
  <br>
  <a href="https://catchlight.hyperlogue.tech/"><strong>在浏览器里直接和 Lan 互动 →</strong></a>
</p>

## 在线体验

无需安装。每个演示都会加载示例角色 Lan：

| 演示 | 内容 | 链接 |
| --- | --- | --- |
| **认识 Lan** | 视线跟随指针，点她会有反应，还会说英语、中文和日语。 | [打开首页](https://catchlight.hyperlogue.tech/) |
| **编辑器** | 查看 Lan 的图层、网格和参数，给她摆姿势。 | [打开编辑器](https://catchlight.hyperlogue.tech/?demo=editor) |
| **面部捕捉** | 用摄像头驱动她的头部、眨眼和肩膀。 | [试试面捕](https://catchlight.hyperlogue.tech/?demo=face) |
| **口型同步** | 用示例语音、你自己的音频或麦克风驱动她的嘴。 | [试试口型同步](https://catchlight.hyperlogue.tech/?demo=lipsync) |

摄像头画面和音频只在你的浏览器里处理。

## 亮点

### 一张图生成角色

把一张立绘拖进编辑器，或选择 **File › New Character from Drawing…**。Nano
Banana 3 负责拆图层，并画出口型、闭眼和转头参考；Catchlight
随后自动生成网格、头部与身体转动、头发摆动、眨眼、眼神高光和 21
个口型。付费之前会先显示大致价格，生成之后每个图层都还能继续编辑。已有的分层素材（例如
[See-through](https://github.com/shitagaki-lab/see-through) 的
PSD）也能在同一个向导里打开。

同样的流程也可以在终端里跑，使用你自己的 Gemini key：

```sh
catchlight-editor split drawing.png -o layers/
catchlight-editor rig layers/ -o character.clm --gemini
```

<p align="center">
  <picture>
    <source type="image/avif" srcset="assets/hero.avif">
    <img src="assets/hero.webp" alt="Catchlight 2.5D 动画：一张插画拆成 14 层，由 30,529 个顶点的网格形变，表情由参数驱动" width="840">
  </picture>
</p>

### 细节交给编辑器

Catchlight Editor 是 macOS、Windows 和 Linux
上的桌面应用：浏览图层树，调整参数和表情，修改网格，录制关键形状，还能把评审意见钉在模型的某个部位上。

<p align="center">
  <img src="assets/editor-overview.png" alt="Catchlight Editor：结构树、带网格叠加的角色画布、关键点面板和属性面板" width="840">
</p>

### 任何声音都能对上口型

`startLipSync` 可以用麦克风、实时通话或 `<audio>`、`<video>`
元素驱动角色的嘴，不需要文本。一个 27 KB
的神经网络直接从声音预测口型，延迟约 50 毫秒，不限语言。

### 为编程智能体而生

`catchlight-editor-cli`
会自动找到正在运行的编辑器，智能体改的就是你眼前的模型。仓库自带三个
Skill：编辑模型（`edit-catchlight-model`）、从一张立绘生成模型（`catchlight-model-from-illustration`）、把模型拍成视频（`film-with-catchlight-model`）。

```sh
npx skills add hyperlogue/catchlight --skill edit-catchlight-model --global
```

### 放心商用

代码采用 MIT 或 Apache-2.0 许可。Lan 和仓库里的所有图片都是
CC0：可以直接用在你的产品、直播或游戏里，无需授权。

## 快速开始

### 把角色放进网页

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
button.onclick = () => startLipSync(player); // 麦克风
```

### 安装编辑器

在[下载页](https://catchlight.hyperlogue.tech/#download)获取 macOS、Windows 或
Linux 版本，或者用终端安装：

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh  # macOS 和 Linux
irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex       # Windows
npm install -g @catchlight/editor @catchlight/editor-cli                                      # 任意平台
```

各个 npm 包和 Rust crate 的用途见[英文 README](README.md#what-to-use)。

## 社区

- **晒出你的角色。** 发到
  [Show and tell](https://github.com/hyperlogue/catchlight/discussions/categories/show-and-tell)，我们会在
  README 里展示社区作品。
- **提问和建议。** 问题发到
  [Q&A](https://github.com/hyperlogue/catchlight/discussions/categories/q-a)，想法发到
  [Ideas](https://github.com/hyperlogue/catchlight/discussions/categories/ideas)，中文即可。
- **报告 bug** 请到 [Issues](https://github.com/hyperlogue/catchlight/issues)。

## 许可

模型和图片为 [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/)，软件为
MIT 或 Apache-2.0 双许可。完整条款见[英文 README](README.md#license)。
