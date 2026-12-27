# Aegisub-Rust（SGMY 跨平台 Rust 完整复刻版）

**[English](README.md)** | **[简体中文](README_CN.md)**

[![CI](https://github.com/samgum/aegisub-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/samgum/aegisub-rust/actions/workflows/ci.yml)

**Aegisub-Rust**（`v3.5.1`）是对 [Aegisub (SGMY 分支)](https://github.com/samgum/Aegisub) 的**完整、忠实 Rust 重写版**，原生支持 **Windows、macOS、Linux 以及 Android** 全平台。

本项目以“100% 完整复刻原版全部功能、协议与工具链，并在音视频管线、跨平台一致性、内存安全与触屏体验上只强不弱”为核心准则，采用纯 Rust 模块化 Workspace 架构，无须复杂的 C++ 跨平台构建链即可在桌面端与 Android 移动端稳定运行。

---

## 核心特性与完整复刻清单

### 1. 字幕核心与全格式引擎（`aegisub-core`、`aegisub-ass`、`aegisub-formats`）
- **完整复刻 `libaegisub`**：厘秒级精度 `Time`（`[0, 35_999_994]` ms）、`SmpteFormatter`、`Color`（ASS/SSA/Hex/RGB/RGBA）、ASS 非标准 UUEncode、内联字符串编解码、5 状态 ASS 对白词法分析器（`TokenizeDialogueBody`、`MarkDrawings`、`SplitWords`、`SyntaxHighlight`）、`CalltipProvider`、Unicode 字素簇 `CharacterCount`、编码检测与转换（内置 ISO-6937-2 映射表）、VFR v1/v2 时间码与 SMPTE 丢帧、H.273 YCbCr 色域矩阵、假名/罗马音卡拉 OK 匹配器、7 种关键帧格式、5 种均衡换行算法、MyThes 同义词库、快捷键迁移、MRU、分层配置与 `?token` 路径解析。
- **完整 ASS 数据模型**：`AssFile`、`AssStyle`、`AssStyleStorage`、`AssAttachment`（`.ttf` SSA 命名编码）、`AssExtradata`、全部 56 个按最长前缀排序的 ASS 特效标签原型、`AssParser` 状态机、`AssKaraoke`、`AssExporter`（`AssFixStylesFilter`、`AssTransformFramerateFilter`）及分辨率重采样器 `ResolutionResampler`（拉伸/加黑边/裁边/手动 + `LayoutResX/Y` + YCbCr 色彩转换）。
- **完整 12 种字幕格式读写**：
  - **ASS / SSA**（完整保留 Project Garbage、Extradata 与附件）
  - **SRT**（双向 HTML `<b>/<i>/<u>/<s>/<font>` 标签转换）
  - **LRC 与增强型 LRC**（`<mm:ss.xx>` 逐字卡拉 OK 转 `\kf`、`[offset:]`、清屏时间点、双语同起时间轴）
  - **TTML / DFXP**（`<span>` 逐词 `\kf`、Apple Music `iTunesMetadata` 翻译/音译、`ttm:role="x-bg"` 背景和声自动拆行、无时间轴歌词回退）
  - **Matroska（`.mkv` / `.mka` / `.mks`）**（纯 Rust EBML 解析器提取 `S_TEXT/ASS`、`S_TEXT/SSA`、`S_TEXT/UTF8`，内置 16 MiB 单帧 / 64 MiB 总量安全上限与轨道选择）
  - **EBU Tech 3264 STL**（二进制 GSI 1024B + TTI 128B 块，支持 ISO-6937-2 / 8859-5..8 / UTF-8）
  - **MicroDVD（`.sub`）**、**Adobe Encore**、**TranStation**、**MPEG-4 TTXT**、**纯文本（`.txt`）**。

### 2. 现代化音视频、HDR10/HLG 与 7 大可视化排版工具（`aegisub-audio`、`aegisub-video`、`aegisub-render`）
- **跨平台音频与 DSP 引擎**：
  - 基于 `symphonia` 的纯 Rust 全格式解码（WAV / Wave64 / FLAC / MP3 / AAC / OGG / Opus / MP4 / MKV）+ 空白/噪声虚拟音频 + RAM/HD 缓存 + 混单声道 + 倍频插值。
  - 保调变速 **0.25×–4.0×** WSOLA 时间伸缩引擎（完整 11 档预设 `25%..400%`），内置 `ApplyGainLimiter` 软峰值限幅（`32767 × 0.92`）与无锁音量同步。
  - 基于 `cpal` 的原生低延迟音频播放（Windows WASAPI、macOS CoreAudio、Linux ALSA/Pulse/PipeWire、Android AAudio/Oboe）。
  - 精确复刻 **波形图**（Normal / MaxAvg）与 **FFT 频谱图**（6 档质量、5 档频率曲线、`Green` 与 `Icy Blue` HSL 配色方案）。
  - 完整 **对白打轴** 与 **卡拉 OK 音节打轴** 控制器（关键帧/视频帧/相邻行吸附、Lead-in/Lead-out、音节切分合并栏）。
- **HDR10 / HLG 与杜比视界预览管线**：
  - 精确复刻 16-bit BT.2100 CPU 色调映射管线：SMPTE ST 2084 PQ EOTF（65536 LUT）、ARIB STD-B67 HLG 逆 OETF + 1000-nit OOTF、线性 BT.2020→BT.709 色域矩阵、保亮度扩展 Reinhard 色调映射（参考白 `203 nits`）、色域柔和压缩、sRGB OETF 以及 **8×8 Bayer 有序抖动**。
  - 4K HDR 自动限制预览宽度至 `1920 px` 保障流畅拖拽；区分杜比视界 Profile 7/8 基础层映射与 Profile 5 IPT-ICtCp 安全告警。
  - 支持虚拟视频（`?dummy:...` 纯色/棋盘格）、YUV4MPEG2（`.y4m`）、桌面端 FFmpeg 帧解码桥接、Android MediaCodec 桥接接口、LRU 帧缓存与版本号防抖 `AsyncVideoProvider`。
- **纯 Rust ASS 字幕光栅化器与超画幅检测**：
  - 纯 Rust 跨平台 ASS 渲染引擎（Windows/macOS/Linux/Android 零 C 依赖一致渲染）+ 紧密像素包围盒计算（`GetRenderedBounds`）。
  - 双模式 **字幕超画幅检测**（模式 0：渲染宽度 + `WrapStyle=2` 自动折行比对 + 512 条 LRU 缓存；模式 1：纯文本 UTF-8 字符上限）。
- **全部 7 大可视化排版工具**：十字准星定位、拖拽（`\pos`/`\move`/`\org`）、Z 轴旋转（`\frz`）、X/Y 轴 3D 透视旋转（`\frx`/`\fry`）、缩放（`\fscx`/`\fscy`）、矩形裁剪（`\clip`/`\iclip`）、矢量裁剪（8 种贝塞尔子工具、de Casteljau 细分与 Anti-Grain 平滑）。

### 3. 100% 协议兼容的实时端到端加密协作（`aegisub-collab`）
- 与 C++ 版 `samgum/Aegisub` 客户端及中继服务器**完全线级互通**！
- **端到端加密（E2EE）**：AES-256-GCM 载荷封包（12B 随机 Nonce + 密文 + 16B Tag）、HKDF-SHA256 零知识邀请码密钥包装（`SGMY-XXXX-XXXX`）、8192 条防重放 Nonce FIFO、`0xA5` 16 字节大端二进制帧头 + Zlib 自动压缩（`>512B`，32 MiB 解压防炸上限）。
- **权限与三路合并引擎**：11 个细粒度权限位、7 种角色预设（房主/联合房主/编辑/时间轴/翻译/特效/观众）、500 版本历史三路字段级自动合并、每用户独立协作撤销栈（深度 100）、基于纪元号的主机防脑裂故障转移状态机、WSS 中继 + 局域网主机（TCP `36921`）+ UDP 局域网发现（`36922`）、聊天室与纯内存图片分享。

### 4. AI 字幕套件、CJK 专属工具、控制桥与 MCP 服务（`aegisub-ai`、`aegisub-tools`、`aegisub-cli`）
- **AI 全家桶**：内置 10 组大模型预设（DeepSeek、DeepSeek Pro V4、Gemini、OpenRouter、阿里云百炼 Qwen 3.8、OpenAI、xAI Grok、Ollama、LM Studio、自定义）及 8 组音频打轴引擎预设（Gemini 多模态音频、OpenRouter、OpenAI Transcribe、Groq Whisper、Qwen Omni、SiliconFlow、本地 Whisper、本地强制对齐服务）。API Key 仅驻留内存不落盘、3 次自动兼容回退、标签占位符保护（`⟦0⟧`）、**AI 语法分析**、**AI 批量翻译**（4 种输出模式 + 二阶段自动润色）、**AI 审校**、**AI 自动打轴**（含 50ms RMS 静音谷智能切片器）。
- **SGMY 中日文与歌词工具箱**：修复常见字幕错误、时间轴缝合（含历史记录）、检查样式重叠、字幕文本清理、纯 Rust 中文简繁互转（Android 离线可用）、成对标点检查（11 组中英文成对符号 + 英文撇号免疫）、日语振假名标注（`{sgmy-furigana}` + 读音记忆 + 可选 SudachiPy 自动填充）、音乐滚动歌词生成器（`\move` + 三次缓出曲线 + 双语模糊匹配）、LRC/TTML 工作台、时间轴后处理器、汉字时间轴复制、拼写检查。
- **本地控制桥与 MCP 服务器**：本地 `127.0.0.1` Bearer 认证 HTTP REST 控制桥（`/health` + 14 个 `/api/*` 端点），以及 `aegisub-cli mcp` 标准输入输出 JSON-RPC 2.0 MCP 服务（15 个自动化工具）与离线 `convert`/`inspect` 命令。

### 5. Lua + MoonScript Automation 4、35 国语言与桌面/安卓自适应界面
- **Lua & MoonScript Automation 4**：内置 Lua 5.4 + 5.1/5.2 兼容层及**纯 Rust MoonScript（`.moon`）转译器**，完整支持 `aegisub.*` 接口、1-based `LuaAssFile`、10 类配置对话框控件、`aegisub.re`/`unicode`/`lfs`/`clipboard`/`util`/`karaskel` 及全部 **7 个**官方自动加载脚本（含 `select-overlaps.moon`）。
- **35 种界面语言**：纯 Rust `.po` 解析器与 GNU 复数 AST 求值器，完整内置全部 34 个上游 `.po` 语言包 + `en_US`（含完整简体中文 `zh_CN`、繁体中文 `zh_TW`）。
- **339 个内置命令与自适应 UI**：基于 `egui`/`eframe`，桌面端支持经典四象限布局 + 多视口**独立视频窗口（Detached Video）**，Android 端提供触屏自适应多标签布局 + Kotlin SAF 文件桥（`SafDocumentHelper`）与低延迟 `AudioTrackBridge`；内嵌 84 枚原版 16×16 工具栏 PNG 图标、启动即运行主线程派发的内嵌 `ControlBridgeServer`、非阻塞 Tokio AI/协作/更新后台引擎、实时 60 FPS 音画同步播放、打开 MKV 自动弹出内嵌字幕轨选择器、12 列虚拟化字幕网格、语法高亮编辑框、全部 46+ 对话框与 11 页首选项。

完整逐模块对照表见 [docs/parity/PARITY_MATRIX.md](docs/parity/PARITY_MATRIX.md)。

---

## 自动化测试与多端 CI 验证

- **356 项单元与集成测试**在 **Linux (`x86_64`)** 与 **Windows (`x86_64-msvc`)** 双端 100% 通过，覆盖直接移植自 `samgum/Aegisub` 的 **68 份真实上游测试夹具**（`tests/fixtures/{vfr,keyframe,charset,options,automation}`）。
- CI 同步运行 **`cargo clippy --workspace --all-targets --no-deps`** 静态分析。
- Android CI 每次提交均自动产出原生库 `libaegisub_app.so` 与可直接安装的 **`app-debug.apk`**。

---

## CLI 与 MCP 快速上手

```bash
# 启动 JSON-RPC 2.0 stdio MCP 服务（向 AI 编程助手暴露 15 个字幕工程工具）
aegisub-cli mcp

# 离线字幕格式互转（支持 ASS/SSA/SRT/LRC/TTML/DFXP/MKV/EBU STL/MicroDVD/TTXT/TXT）
aegisub-cli convert input.lrc output.ass
aegisub-cli convert input.ttml output.ass
aegisub-cli inspect movie.ass --from 1 --to 20

# 实时控制运行中的 Aegisub-Rust 图形界面（自动发现 control_bridge.json）
aegisub-cli status
aegisub-cli qa
aegisub-cli lines shift --ms -200
```

---

## 项目架构（Cargo Workspace）

| Crate | 职责说明 |
| :--- | :--- |
| `crates/aegisub-core` | 完整 `libaegisub` 核心库（时间、颜色、词法、VFR、YCbCr、编码、假名、快捷键、选项、路径等） |
| `crates/aegisub-ass` | ASS 数据模型、56 标签原型、状态机解析器、导出滤镜、分辨率重采样、撤销/选择/搜索控制器 |
| `crates/aegisub-formats` | 12 种字幕格式读写器 + 纯 Rust Matroska EBML 字幕轨道提取器 |
| `crates/aegisub-audio` | 多格式音频解码、WSOLA 0.25×–4.0× 保调变速、限幅器、FFT、波形/频谱渲染、打轴控制器、切片器 |
| `crates/aegisub-video` | HDR10/HLG 16-bit 色调映射、杜比视界处理、视频提供器、缓存、异步管线、7 大可视化工具 |
| `crates/aegisub-render` | 纯 Rust ASS 字幕光栅化引擎、像素包围盒测量、双模式超画幅检测、字体收集器 |
| `crates/aegisub-collab` | 线级兼容 E2EE 加密、权限系统、0xA5 二进制协议、三路合并、故障转移、WSS/LAN 传输 |
| `crates/aegisub-ai` | OpenAI/Gemini/Whisper/LocalAligner 客户端、语法分析、批量翻译、审校与音频自动打轴 |
| `crates/aegisub-tools` | 批量修复、缝合、样式重叠、简繁转换、文本清理、标点检查、振假名、滚动歌词、LRC/TTML 工作台、控制桥 |
| `crates/aegisub-i18n` | 31 语言 `.po` 解析器与 gettext 运行时 |
| `crates/aegisub-automation` | Lua Automation 4 引擎、`LuaAssFile`、配置对话框、预载模块与脚本管理器 |
| `crates/aegisub-commands` | 全部 339 个内置命令、菜单/工具栏/快捷键 JSON 加载与版本迁移 |
| `crates/aegisub-cli` | `aegisub-cli` 命令行与 MCP 服务器可执行文件 |
| `crates/aegisub-app` | 跨平台图形界面主程序（桌面端 `aegisub-rust` + Android 原生库 `libaegisub_app.so`） |
| `android/` | Android Gradle / Kotlin / NDK 打包工程（支持 `arm64-v8a`、`armeabi-v7a`、`x86_64`） |

---

## 构建与 CI 说明

### GitHub Actions 云端自动构建（推荐）
每次推送自动触发 **Linux（`x86_64`）**、**Windows（`x86_64-msvc`）** 完整编译与全量单元测试，以及 **Android（`arm64-v8a`）** 交叉编译；macOS 打包支持通过 `workflow_dispatch` 手动按需触发或在发布 `v*` 标签时构建。

### 桌面端构建与测试
```bash
# 运行全部 Workspace 单元与集成测试
cargo test --workspace

# 编译桌面 GUI 与 CLI/MCP 发布版
cargo build --release -p aegisub-app -p aegisub-cli

# 运行 MCP 服务器或离线格式转换
cargo run -p aegisub-cli -- mcp
cargo run -p aegisub-cli -- convert input.lrc output.ass
```

### Android 交叉编译与打包
```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk
cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build --release -p aegisub-app --lib --no-default-features --features android
cd android && ./gradlew assembleRelease
```

---

## 开源协议

本项目遵循 **BSD-3-Clause** 开源协议，详见 [LICENSE](LICENSE)。
