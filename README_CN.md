# Aegisub-Rust · SGMY 3.5.1

[English](README.md) · [持续集成与安装包](https://github.com/samgum/aegisub-rust/actions/workflows/ci.yml) · [差距与验收报告](docs/AUDIT_GAPS.md) · [本轮实测结果](docs/ACCEPTANCE.md)

这是以 [samgum/Aegisub 的 SGMY 分支](https://github.com/samgum/Aegisub/tree/17f9fbf) 为参照的跨平台 Rust 字幕编辑器。项目目标是保留原版的编辑习惯、文件语义、命令、渲染效果与协作行为。工作区版本号沿用 3.5.1，完整还原仍在逐项验证。

![简体中文主窗口，可见视频、音频频谱、卡拉 OK、ASS 语法高亮和 12 列字幕网格](docs/screenshots/01-zh-CN.png)

截图来自 Release 程序的实际窗口。验收工程使用[中英日 ASS 样例](assets/samples/harbour.ass)、虚拟棋盘格视频和测试音频。还可查看[繁体中文](docs/screenshots/02-zh-TW.png)、[英文波形视图](docs/screenshots/03-en.png)、[样式实时预览](docs/screenshots/04-style.png)、[200% 放大](docs/screenshots/23-zoom.png)和[窄屏编辑](docs/screenshots/25-mobile-edit.png)。

## 下载与安装

进入 [GitHub Actions](https://github.com/samgum/aegisub-rust/actions/workflows/ci.yml)，打开目标提交的成功运行，在 **Artifacts** 下载对应平台产物。先解压 GitHub 生成的外层 ZIP。下载可能需要登录 GitHub。[Release 工作流](https://github.com/samgum/aegisub-rust/actions/workflows/release.yml)按需构建更多架构。工作流只上传产物，不自动发布 GitHub Release。

| 平台 | 文件 | 使用方法 |
|---|---|---|
| Windows x64 安装版 | `Aegisub-Rust-3.5.1-x64-Setup.exe` | 选择简体中文、繁体中文或英文，安装给当前用户。可选桌面快捷方式及 ASS、SSA、SRT、LRC、TTML 的“打开方式”注册。保留现有默认程序。可从系统“已安装的应用”卸载。 |
| Windows x64 便携版 | `Aegisub-Rust-3.5.1-windows-x64-portable.zip` | 整包解压，保留 `assets`，启动 `aegisub-rust.exe`。偏好设置仍保存在应用用户目录。 |
| Linux x86_64 | `Aegisub-Rust-3.5.1-linux-x86_64.deb` | 在满足包依赖的 Debian 系发行版运行 `sudo apt install ./Aegisub-Rust-3.5.1-linux-x86_64.deb`，从应用菜单或命令行启动。 |
| Linux 完整包 | `Aegisub-Rust-3.5.1-linux-x86_64.tar.gz` | 用 `tar -xzf` 解压，在目录中执行 `./aegisub-rust`。系统需提供兼容的 glibc、OpenGL、窗口和音频运行库。 |
| Android | `Aegisub-Rust-3.5.1-android-arm64-v8a.apk` | 在 ARM64 设备上打开 APK，或运行 `adb install -r Aegisub-Rust-3.5.1-android-arm64-v8a.apk`。Release 另有 `-android-universal.apk`，覆盖 arm64-v8a、armeabi-v7a 和 x86_64。 |
| macOS Intel / Apple Silicon | `Aegisub-Rust-3.5.1-macos-universal.dmg` | 打开[已验证的双架构镜像](https://github.com/samgum/aegisub-rust/actions/runs/52194035299)并将 `Aegisub-Rust.app` 拖到“应用程序”。[双架构工作流](.github/workflows/macos-universal.yml)同时构建两个架构，单独的 ARM64 任务用 `-macos-arm64.dmg` 后缀。当前配置为临时签名，尚无 Developer ID 签名与公证。 |

**Android CI 包仅供测试。** 测试包使用单独包名 `org.sgmy.aegisub.test` 与公开的 Android 测试签名。建议用测试文件体验，只从可信运行记录获取更新。配置私有签名的发行包使用 `org.sgmy.aegisub`。详见[打包、签名与卸载核验](docs/audit-packaging.md)。

## 视频、音频和字体

- **桌面端打开 MP4、MKV、HEVC 等压缩视频需要 FFmpeg 和 FFprobe**。两者应在应用可用的 `PATH` 中，安装包没有内置它们。Windows 可用 `where.exe ffmpeg` 与 `where.exe ffprobe` 检查。修改环境变量后重新启动应用。Debian 系可安装 `sudo apt install ffmpeg libass9`。macOS 使用 Homebrew 时可运行 `brew install ffmpeg libass`。桌面启动器和终端的 PATH 可能不同。
- 主界面和字幕渲染器共享[内嵌 Noto Sans CJK SC Regular](assets/fonts/README.md)。系统字体集按具体字面索引加载。ASS 文件内的字体附件也可供渲染器使用。建议在样式编辑器直接预览目标字号下的汉字和假名。
- 桌面端可在“首选项 → 视频”选择可用的渲染器。Linux 使用 `libass.so.9`，Windows 读取主程序旁的 `libass-9.dll` 及其依赖，macOS 检查应用 Frameworks 与常用 Homebrew 目录。原生库不可用时使用纯 Rust 渲染器。Android 使用系统视频解码和 Rust 字幕渲染。详见[字体与渲染审计](docs/audit-render.md)。

## 常用操作

1. **开始编辑**。拖入字幕文件，或从“文件”菜单打开。上方显示视频、音频和行编辑器，下方网格可切换列。样式编辑器可预览字体、缩放、旋转、描边、阴影和颜色。
2. **打开视频**。桌面端持续读取 FFmpeg 解码流，缓存已解码的帧。程序在后台索引关键帧和准备内嵌音轨。手动加载的关键帧优先。MKV 支持选择可读的文本字幕轨，导入后请另存字幕。
3. **放大画面**。拖动视频与编辑器之间的竖线调整宽度，拖动网格上方的横线调整高度。双击分隔线恢复默认比例。鼠标置于画面上滚轮缩放，按住中键拖动，或打开“平移”。点击“适应”重新查看完整画面。
4. **打轴与排版**。在波形和频谱之间切换，拖动起止线，结合视频帧、关键帧与相邻行校对。卡拉 OK 可拆分、合并、右键试听。变速范围为 0.25×–4×。七类可视化工具包括十字定位、拖动、Z 轴旋转、X/Y 轴旋转、缩放、矩形裁剪和矢量裁剪。超画幅提示可按渲染宽度或字符数判定。
5. **保存和恢复**。建议保留一份 ASS 母版，再导出目标格式。程序在关闭和切换文档时提示未保存的修改，可在首选项设置自动保存间隔和备份目录。Android 使用系统文件选择器，导入镜像和解码音频需要本地可用空间。

## 格式与 SGMY 功能

| 功能 | 范围 |
|---|---|
| 读写 | ASS、SSA、SRT、普通与增强 LRC、TTML/DFXP、MicroDVD、TTXT、TXT。TTML 包括部分 Apple Music 翻译、音译及 `x-bg` 和声语义。跨格式转换可能损失样式或时间精度。 |
| 单向处理 | 导入 MKV/MKA/MKS 文本字幕轨。导出 EBU Tech 3264 STL、Encore、TranStation。传统编码的字符集有限，参见[格式与独立读取测试](docs/audit-formats.md)。 |
| 字幕工具 | 常见错误修复、缝合时间轴、样式重叠、文本清理、成对标点、[简繁转换](docs/audit-chinese.md)、日语振假名、滚动歌词、LRC/TTML 工作台。自动注音需桌面 Python、SudachiPy 和词典。 |
| AI | 语法分析、批量翻译、审校、音频打轴。发起请求时会向选定服务传输相应字幕或音频。打轴可选整段、选区或自定义时间。局部替换以行中点判断范围，保留注释与范围外的行。应用前核对范围和输出方式。 |
| Automation 4 | 官方 Lua 与 MoonScript 脚本、管理器、参数窗口、导出过滤器。仅加载可信脚本。已验证脚本和兼容限制见[自动化审计](docs/audit-automation.md)。 |
| 协作 | 从“协作”创建或加入房间。局域网或中继传输文档快照、操作、成员状态和聊天。邀请链接可能包含入房凭据，请勿公开。[跨实现测试](docs/audit-collab.md)说明 C++ 与 Rust 的互通范围。 |

## CLI 和 MCP

离线检查与格式转换无需启动 GUI。以下命令以仓库根目录或完整包目录为工作目录，假设 CLI 已在 PATH 中。

```sh
aegisub-cli inspect assets/samples/harbour.ass --from 1 --to 5
aegisub-cli convert assets/samples/harbour.ass harbour.srt
```

实时操作先启动编辑器，在“控制桥与 MCP”确认服务已开启。控制桥监听本机回环地址，CLI 从用户目录发现当前实例。可通过 `--control-file` 或 `AEGISUB_CONTROL_FILE` 指定独立实例。发现文件包含访问凭据，请勿分享。

```sh
aegisub-cli health
aegisub-cli status
aegisub-cli qa --max-cps 18
aegisub-cli seek --frame 24
aegisub-cli capture --frame 24 --output frame.png
aegisub-cli mcp
```

MCP 使用标准输入输出上的 JSON-RPC。把客户端配置里的可执行文件路径换成对应平台的绝对路径。

```json
{"mcpServers":{"aegisub":{"command":"/usr/bin/aegisub-cli","args":["mcp"]}}}
```

15 个工具涵盖状态、行列表、批量编辑、选区、样式列表、样式更新、脚本信息、打开、保存、撤销重做、视频定位、视频抓帧、质量检查、翻译和格式转换。[端到端测试](tests/gui_mcp.py)在隔离目录启动真实 GUI 和 MCP 进程。翻译请求由本地模拟服务处理，不能说明外部模型的翻译质量。

## 构建与验收

仓库为 14 个 crate 组成的 Cargo 工作区。[CI 配置](.github/workflows/ci.yml)包含依赖安装、稳定版 Rust、工作区测试、Clippy、Release 构建与打包步骤。在有工作流权限的检出目录中可直接触发云端构建。

```sh
gh workflow run ci.yml --ref main
gh workflow run android-smoke.yml --ref main
gh workflow run macos-universal.yml --ref main
gh workflow run release.yml --ref main -f include_macos=true
```

常规推送只运行 Linux、Windows 与 Android。macOS 由手动输入或标签触发。Android 使用 JDK 21、Gradle 8.10.2、cargo-ndk 和 Android NDK。[模拟器工作流](.github/workflows/android-smoke.yml)使用独立测试输入法，普通 APK 不含测试驱动。参见 [Android 验收记录](docs/audit-android.md)和[模拟器原生视频截图](docs/screenshots/android-video.png)。

已有桌面可执行文件时，可在足够大的显示器上运行 `aegisub-rust --screenshot-suite screenshots`。Linux CI 在 1920×1200 的 Xvfb 和软件 OpenGL 环境中采集窗口。**gui-screenshots** 产物包含 PNG 与播放测量，**command-dispatch** 记录隔离样例中的命令调用结果。命令注册、可触发和交互等价需要分别验证。当前证据和限制见[验收报告](docs/AUDIT_GAPS.md)。

## 许可

参见[项目许可](LICENSE)、[字体许可](assets/fonts/OFL.txt)、[ICU 数据许可](assets/icu/LICENSE)和[图标来源](assets/icons/README.md)。外部工具与可选库遵循各自的许可。
