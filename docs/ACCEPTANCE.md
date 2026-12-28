# SGMY 3.5.1 跨平台验收记录

## 可复核的版本

| 项目 | 代码与运行 | 实测 |
|---|---|---|
| 参照 | [上游源码 17f9fbf](https://github.com/samgum/Aegisub/tree/17f9fbf) · [Windows 便携版截图](https://github.com/samgum/aegisub-rust/actions/runs/52186439845) | 源码和公开便携版分别核对。原版程序窗口标识 92484d75f。 |
| Windows、Linux、ARM64 APK | [32a28c4 常规 CI](https://github.com/samgum/aegisub-rust/actions/runs/52194736632) | Linux 407 项、Windows 403 项均通过，0 失败、0 忽略。Linux Clippy 通过，仍有警告。Windows 完成安装、文件注册、CLI 及卸载检查。Linux 完成 DEB、完整包和程序启动检查。Android 完成编译、签名与对齐校验。 |
| Android 三架构 APK | [1b19fc5 Release](https://github.com/samgum/aegisub-rust/actions/runs/52194076974) | 实际检查三套 ELF 原生库，分别为 arm64-v8a、armeabi-v7a、x86_64。其 ARM64 原生库与 32a28c4 单架构包内的库逐字节相同。公开测试签名、隔离测试包名。 |
| Android 设备接口 | [1b19fc5 模拟器](https://github.com/samgum/aegisub-rust/actions/runs/52194080707) | AOSP API 35 x86_64 单独安装验收 APK，系统选取 ASS、真实点按、测试 IME、原始 URI 写回重读、AudioTrack、MP4 画面及关键帧均通过。 |
| macOS | [1b19fc5 双架构工作流](https://github.com/samgum/aegisub-rust/actions/runs/52194035299) | Intel 工作区 403 项测试通过。两套程序分别构建 x86_64 和 arm64，并通过 lipo 架构核验、临时签名与 codesign 检查、DMG 生成和 hdiutil 验证。尚未实测 Apple Silicon 真机启动，未做 Developer ID 签名与公证。 |
| 打包程序媒体读取 | [d8338d4 DEB 实跑](https://github.com/samgum/aegisub-rust/actions/runs/52194204028) | 三段合成 10 位 HEVC，分别为 BT.709 MP4、HLG MKV 和 4K PQ MP4。1 → 6 → 1 跳转顺序、色条分离、同帧复现通过。SDR 像素与独立解码比对通过。 |

这些版本之间的应用代码差异仅为桌面自动截图模式等待窗口过渡结束和按逻辑尺寸检查窗口。其余差异在打包与验收脚本及文档。Windows 和 Linux 的命令行视频路径依赖外部 FFmpeg 与 FFprobe。仓库没有发布新标签或对外发布安装包。

## 截图和视频

Windows 直接运行 GitHub Actions 生成的 x64 便携版，使用隔离配置，未在本机编译、单测或打包 Rust。Linux 使用 Xvfb 和软件 OpenGL。两端均采集并目检了 70 个场景，含 11 页首选项、5 个窄屏标签、三种主界面语言、实际预览、放大、1366×768 布局及核心与扩展对话框。末轮 Linux 的 70 个 PNG 与 d8338d4 的图像相同。Windows 150% 缩放下复查了 54 张变化的截图，其余 16 张与此前已检查的文件相同。补充语言名称、修复选项翻译、扩大脚本管理器有效高度后，原先语言列表的方框及脚本列表底部的遮挡在复查图中消失。部分脚本自带描述、运行日志和技术名称仍是英文。

| 环境 | 预览纹理变化 | 首帧 | P95 帧间隔 | 相邻前进 / 缓存回退 | 三次远跳范围 |
|---|---|---|---|---|---|
| [Windows x64 本机](audit/playback-windows-d8338d4.json) | 83 次 / 3.477 秒 | 355 ms | 48.7 ms | 16.2 / 8.5 ms | 179–193 ms |
| [Linux CI](audit/playback-linux-32a28c4.json) | 82 次 / 3.511 秒 | 243 ms | 64.6 ms | 45.9 / 36.7 ms | 264–299 ms |

播放基准是 1920×1080、24 fps、六秒、无音轨的 H.264 测试图。采集的是应用提交的预览纹理变更次数。平均值不能保证每帧等间隔，样片也没有复现所有长片、网络存储、硬件加速、VFR 或音画同步条件。

## 证据范围

- [339 个名称](audit/bindings.tsv)与[命令运行记录](audit/dispatch-aa046fe.tsv)逐项对应。32a28c4 的命令 TSV 与该记录一致。93 个队列请求的下游交互仍须分别核验。静态[控件索引](audit/dialogs.tsv)收录 843 个直接构造点，包含布局对象。
- [Linux 的实际运行日志](https://github.com/samgum/aegisub-rust/actions/runs/52194736632/job/161402427209)含两种字幕渲染器、七个官方脚本、两个社区脚本、15 个 MCP 工具及 C++/Rust 协作互操作。AI 端点为本地模拟。协作没有连接真实公共房间。
- 安装器及 Windows GUI 均含 11 个图标资源。已核对便携 ZIP、APK 的 CRC、归档内字体及图标，并检查 Linux tar.gz 可执行位。未在用户电脑安装软件或重写默认文件关联。
- [总审计](AUDIT_GAPS.md)和[分项表](parity/PARITY_MATRIX.md)列出边界。没有以截图、注册数、CI 通过或 SHA-256 一致推断全部控件和业务效果等价。
