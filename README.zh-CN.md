<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <img src="assets/title.jpg" alt="Catchlight：2.5D 角色动画" width="960">
  </a>
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <strong>简体中文</strong> ·
  <a href="README.ja.md">日本語</a>
</p>

# Catchlight

[![在线演示](https://img.shields.io/badge/在线演示-立即体验-1c6db5?style=for-the-badge)](https://catchlight.hyperlogue.tech/)
[![stars](https://img.shields.io/github/stars/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/stargazers)
[![discussions](https://img.shields.io/github/discussions/hyperlogue/catchlight?style=for-the-badge&color=72bffb)](https://github.com/hyperlogue/catchlight/discussions)

**只需一张立绘，让 2.5D 角色动起来。** Catchlight 是一套开源的 2.5D 角色动画工具链：把插画交给你自己的 AI 编程智能体，由你来指导它。智能体会把插画拆分为图层，绑定为可形变的网格，加上头发物理、表情与口型同步，再以一轮轮审阅片段展示成果，供你评论。角色可在浏览器（WebGPU / WebGL2）和原生 Rust 中流畅运行。

<p align="center">
  <a href="https://catchlight.hyperlogue.tech/">
    <picture>
      <source type="image/avif" srcset="assets/live.avif">
      <img src="assets/live.webp" alt="Catchlight 首页上的示例角色的视线跟随光标移动，点击会微笑或惊讶，还能实时对口型说话" width="400">
    </picture>
  </a>
  <br>
  <a href="https://catchlight.hyperlogue.tech/"><strong>在浏览器中体验演示 →</strong></a>
</p>

## 在线体验

无需安装，所有演示都在浏览器中直接运行。

| 演示 | 内容 | 链接 |
| --- | --- | --- |
| **角色互动** | 视线会跟随你的光标，点击或轻触她会有互动反应，还能用英语、中文和日语说话。 | [打开首页](https://catchlight.hyperlogue.tech/) |
| **编辑器** | 回放一次真实的创作过程：智能体按轮次提交审阅片段，人来评论、挑选并最终确认。随时暂停，亲自上手。 | [打开编辑器](https://catchlight.hyperlogue.tech/?demo=editor) |
| **面部捕捉** | 通过摄像头实时捕捉你的转头、眨眼和肩部动作，驱动模型同步运动。 | [试试面捕](https://catchlight.hyperlogue.tech/?demo=face) |
| **口型同步** | 用示例语音、本地音频文件或麦克风，实时驱动她的口型。 | [试试口型同步](https://catchlight.hyperlogue.tech/?demo=lipsync) |
| **灯塔咖啡馆** | 把焦点从熟睡的小猫移到远处的港口，移动镜头感受景深和视差。还可以下载场景和角色模型。 | [体验场景](https://catchlight.hyperlogue.tech/?demo=scene) |

面部捕捉和口型同步在浏览器内处理摄像头画面和麦克风音频。

## 亮点

### 一张立绘，自动生成可动角色

把一张立绘拖进编辑器，或选择 **File › New Character from Drawing…**。Nano Banana 3 会自动拆分图层，并生成口型、闭眼和转头参考；随后 Catchlight 自动构建网格、头身转动、头发物理摆动、眨眼、眼神高光以及 21 种口型同步形态。调用前会先给出预估费用，生成后的每个图层依然可以自由编辑。如果你手头已有分层素材（例如 [See-through](https://github.com/shitagaki-lab/see-through) 导出的 PSD），也可以直接在同一个向导里导入。

使用自己的 Gemini API 密钥运行以下命令时，拆分图层会发出两次付费请求，生成参考图最多还会发出三次。输出为独立的 `.clm` 模型。

```sh
catchlight-editor config set-key --gemini
catchlight-editor split drawing.png -o layers/
catchlight-editor rig layers/ -o character.clm --gemini
```

<p align="center">
  <picture>
    <source type="image/avif" srcset="assets/hero.avif">
    <img src="assets/hero.webp" alt="Catchlight 2.5D 动画：一张插画拆成 14 层，由 30,529 个顶点的网格形变，表情由参数驱动" width="840">
  </picture>
</p>

### 用桌面编辑器精调细节

Catchlight Editor 是面向 macOS、Windows 和 Linux 的原生桌面应用。你可以在里面浏览图层树、调整参数和表情、微调网格、记录关键点，还能把评审意见直接钉在模型的具体部位上。

<p align="center">
  <img src="assets/editor-overview.png" alt="Catchlight Editor：结构树、带网格叠加的角色画布、关键点面板和属性面板" width="840">
</p>

### 不限语言，开口即同步口型

`startLipSync` 支持从麦克风、实时通话或网页中的 `<audio>` / `<video>` 元素直接同步角色口型，无需文字稿。内置的 27 KB 神经网络直接从声音预测口型，延迟约 50 毫秒，不限语种。

### 原生支持 AI 编程助手

`catchlight-editor-cli` 会自动连接正在运行的编辑器，让 AI 助手直接修改你眼前打开的模型。仓库内置两个 Skill：从立绘制作角色、并按你在审阅片段上的评论逐轮修改（`author-catchlight-character`），以及将模型渲染成视频（`film-with-catchlight-model`）。

```sh
npx skills add hyperlogue/catchlight --skill author-catchlight-character --global
```

### 开源免费，放心商用

软件代码采用 MIT / Apache-2.0 双许可；除非另有标注，模型和图片均采用 CC0 协议。

## 快速开始

### 把角色放进网页

```sh
npm install @catchlight/player
```

将模型放在网站的 `/models/character.clm` 路径下，或修改下面的 URL。

```html
<canvas style="width: 400px; height: 500px"></canvas>
<button type="button" aria-pressed="false">麦克风</button>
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

### 安装编辑器

在[下载页](https://catchlight.hyperlogue.tech/#download)获取 macOS、Windows 或 Linux 安装包，或者通过终端安装：

```sh
curl -fsSL https://github.com/hyperlogue/catchlight/releases/latest/download/install.sh | sh  # macOS 和 Linux
irm https://github.com/hyperlogue/catchlight/releases/latest/download/install.ps1 | iex       # Windows
npm install -g @catchlight/editor @catchlight/editor-cli                                      # macOS/Linux x64 或 arm64，Windows x64
```

用 `catchlight-editor character.clp` 打开项目后，编辑器会自动保存修改。`.clm` 模型以只读方式打开。如需修改，请选择 **Edit a copy**，将副本保存为新的 `.clp` 文件，再导出供播放器使用的 `.clm` 模型。

各 npm 包和 Rust crate 的详细分工见[英文 README](README.md#what-to-use)。

## 社区

- **晒出你的角色。** 欢迎把作品发到 [Show and tell](https://github.com/hyperlogue/catchlight/discussions/categories/show-and-tell)，我们会在 README 中精选展示社区角色。
- **提问与建议。** 遇到问题请到 [Q&A](https://github.com/hyperlogue/catchlight/discussions/categories/q-a)，有新想法欢迎发到 [Ideas](https://github.com/hyperlogue/catchlight/discussions/categories/ideas)，直接用中文交流即可。
- **反馈问题。** 发现 bug 请提交到 [Issues](https://github.com/hyperlogue/catchlight/issues)。

## 许可

除非另有标注，模型与图片采用 [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/) 协议，软件采用 MIT / Apache-2.0 双许可。完整条款见[英文 README](README.md#license)。
