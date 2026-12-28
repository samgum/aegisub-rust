# 打包对照与验收

对照 [SGMY 17f9fbf 的 packages](https://github.com/samgum/Aegisub/tree/17f9fbf/packages) 和 Rust `1d650fa`。原版含 Inno Setup 文件注册、桌面入口、图标和 macOS Bundle。Rust 基线 CI 的桌面产物仅含两份二进制，Android 为 Debug APK。Release 的桌面归档带资源，但不生成 Setup、DEB 或 DMG，Android 的 `assembleRelease` 没有签名配置。

## 产物与自动检查

[CI](../.github/workflows/ci.yml) 在 main 的 push、PR 及手工触发时运行。手工勾选 `run_macos` 增加 macOS。[Release](../.github/workflows/release.yml) 复用相同任务，手工勾选 `include_macos` 或推送 v 前缀标签时构建 macOS。两个工作流只上传 Actions 产物。版本取自工作区 Cargo.toml，Android 另核对 Gradle 版本。

| 平台 | Actions 产物 | 自动验收范围 |
|---|---|---|
| Windows x64 | `aegisub-rust-windows-x86_64` | [打包脚本](../packaging/windows/package.ps1) 检查便携 ZIP 文件清单，运行 Inno Setup 简体中文静默安装，核对程序、字体、五种文件关联，运行 CLI，再卸载和检查残留。 |
| Linux x86_64 | `aegisub-rust-linux-x86_64` | [打包脚本](../packaging/linux/package.sh) 校验 desktop 文件、生成 DEB 依赖、解包检查二进制并运行 CLI，核对完整 tar.gz。另上传真实 OpenGL 窗口截图 `gui-screenshots`。 |
| Android ARM64 或通用 | `aegisub-rust-android-arm64-v8a`、`aegisub-rust-android-universal` | [打包脚本](../packaging/android/package.sh) 使用 Release 变体，检查签名、ZIP 对齐、包名、原生库和字体。普通 CI 编译 arm64-v8a，Release 另含 armeabi-v7a、x86_64。 |
| macOS arm64 | `aegisub-rust-macos-arm64` | [打包脚本](../packaging/macos/package.sh) 检查 plist、二进制架构、临时签名及 DMG 完整性。未配置开发者证书和公证。 |

Windows 安装器使用 Inno Setup 6.5+ [官方语言包](https://jrsoftware.org/inno-setup/translations)，工作流按提交号和 SHA-256 校验简繁中文翻译文件，可选英文、简体中文和繁体中文。用户级安装提供开始菜单和可选桌面快捷方式。可选文件关联仅向“打开方式”注册 ASS、SSA、SRT、LRC、TTML，保留现有默认程序。Linux 的 `.deb` 依赖由 Ubuntu 构建环境解析，旧版发行版需核对 glibc。tar.gz 包含应用和资源，FFmpeg、图形及音频运行库由系统提供。

## Android 签名

普通 CI 及没有签名配置的 Release 使用 [Android 开源项目的公开测试签名](https://android.googlesource.com/platform/build/+/refs/tags/android-15.0.0_r1/target/product/security/) 和单独包名 `org.sgmy.aegisub.test`。签名文件按 SHA-256 校验。**仅供测试**，任何人都能制作同签名更新，勿用于敏感数据。正式发行使用独立包名 `org.sgmy.aegisub`。需要为 Release 配置名为 `ANDROID_KEYSTORE_BASE64`、`ANDROID_STORE_PASSWORD`、`ANDROID_KEY_ALIAS`、`ANDROID_KEY_PASSWORD` 的 Actions Secrets，配置不全会终止打包。

## 已核验证据

* [Windows 1ecfe49](https://github.com/samgum/aegisub-rust/actions/runs/52186223875/job/161375075828) 已通过便携 ZIP 检查、Inno Setup 编译、简体中文静默安装、CLI 启动、五种扩展名注册及卸载。另下载该次产物检查了 PE 资源。GUI 的 Machine 为 0x8664、Subsystem 为 2，GUI 和安装引导程序均含 11 个图标资源，包含 16、32、48、64 和 256 像素规格。便携包内含 Noto CJK 文件及许可。Inno Setup 使用 32 位引导程序安装 64 位应用。
* [Linux b0f744d](https://github.com/samgum/aegisub-rust/actions/runs/52186440132/job/161375782131) 在 Xvfb 中采集 GUI，完成 DEB 生成及解包、CLI 启动、完整 tar.gz 和上传。与首轮相比，CI 与 DEB 增补 X11 的 libxkbcommon-x11-0 运行库。
* [Android 83f70fb](https://github.com/samgum/aegisub-rust/actions/runs/52185721676/job/161373424848) 已核实 arm64-v8a Release 变体的测试包名和签名，apksigner 报告 v2、v3 均验证通过。手机安装与运行结果单独核查。

这些链接证明对应提交的独立任务，完整构建状态以最新提交为准。

## 人工验收边界

以上为脚本检查项。每次构建以具体运行的日志和产物为准。还需在干净系统安装和升级，确认图标、启动、文件关联、中文路径与用户数据保留。Android 需在目标 ABI 验证安装、启动、触摸键盘、SAF 和音频。macOS 需检查 Finder 拖入安装、首次启动和系统安全提示。

## 扩展打包核查

[8665f1e 手动 Release](https://github.com/samgum/aegisub-rust/actions/runs/52188922778) 的 Linux、Windows 及 Android 三个打包任务均成功。Android 通用 APK 内含 arm64-v8a、armeabi-v7a 和 x86_64 三套原生库。该次 macOS ARM64 任务未获得 GitHub 托管运行器，平台取消了该任务。新增[手动双架构工作流](../.github/workflows/macos-universal.yml)，使用 Intel Mac 测试并交叉构建 arm64，合并后用 lipo、codesign 和 hdiutil 核验。日常推送不启动 macOS。

[第二轮双架构构建](https://github.com/samgum/aegisub-rust/actions/runs/52194035299) 已成功。首轮发现 lipo 的 -verify_arch 参数须位于输入文件之后，现已在两条 macOS 打包路径改正。Intel 测试、arm64 交叉构建、Intel 构建、双架构合并和镜像验证分开执行。最终产物为 Aegisub-Rust-3.5.1-macos-universal.dmg，使用临时签名。[三架构 Android Release](https://github.com/samgum/aegisub-rust/actions/runs/52194076974) 同样使用 1b19fc5 并已通过。
