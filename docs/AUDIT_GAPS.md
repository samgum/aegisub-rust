# SGMY 3.5.1 对照审计

基线为全新浅克隆 samgum/Aegisub 的 `17f9fbf`（meson.build 3.5.1），Rust 为 `1d650fa`。下列项目记录基线问题，修订与验证证据另列。没有以旧进度、命令数量或对话框布尔值作为验收。

* [文件清单](audit/files.tsv) 覆盖上游 2,121 个 Git 条目，基线 Rust 有 1,069 个，872 个上游对象可找到相同内容。未命中包括已重写的源码。哈希只证明字节相同。
* [命令与绑定](audit/bindings.tsv) 逐一列出 259 个 CMD_NAME 字面量、菜单、工具栏、通用及 macOS 快捷键。Rust 内置命令源码均可找到对应字符串。另有 80 个动态最近文件槽。仍需按上下文逐键实测。
* [控件索引](audit/dialogs.tsv) 从 40 个 dialog_*.cpp 及 preferences.cpp 抽取可定位的 wx 构造点。同一源文件可含多个窗口，工厂、继承和动态控件不在简单匹配范围。

## 可从代码直接复现的缺口

|影响|证据及复现路径|
|---|---|
|视频拖动、播放卡顿|provider.rs 每次 get_frame 均启动 ffmpeg 并 -frames:v 1。video_box.rs 缓存未命中就在界面线程再次调用 get_frame_sync。正在解码时新请求会令完成帧被丢弃。跳转时重复转换全片关键帧。|
|无法放大|video_box.rs 分别用 min 限制放大后宽高。画布比例不一致时会拉伸。app.rs 等分两列并限制高度 520。|
|字体和语言|app.rs 只取系统字体路径，丢弃 FontInfo.index，无内嵌字体。App/Language 为空时没有主动探测。菜单未使用 Menu bar 翻译上下文，主界面大量硬编码英语。|
|图标|基线存在 assets/bitmaps 和部分 16px 映射，但遗漏 tool/time/fix_common_errors 等，未绑定窗口、PE、桌面包和启动器图标。|
|字幕与编辑器|渲染器缺字用矩形替代，网格和编辑器只检查字符数。样式预览使用 egui 普通字，不使用 ASS 字体和描边。|
|假操作与交互|app.rs 的 CopyFrameToClipboard 写临时文件，NewWindow 等分支为空。grid.rs 上下文子菜单只显示 Submenu 字符串。选择行的 Regex 选项不参与匹配。capture_egui_hotkey 只检测 17 个键，固定 Subtitle Grid 上下文。|
|持久化与移动端|应用构造只读默认值，未见 eframe::App::save。窄屏网格最小 480px。Android 仅有启动意图读取，未证实 Kotlin 到 Rust 的选取、原位写回或回放。|
|打包|CI 桌面端只上传两个程序，Android 为 Debug，Release 无完整签名链。缺正式 Windows 安装程序、Debian、DMG 和截图实跑。|

## 仍需建立的验收证据

逐命令操作后要检查文件、选区、撤销和磁盘内容。逐窗口要核对取消/应用/重启、键盘、鼠标及预览。需独立实测 MP4/MKV/VFR、HEVC、HDR10/HLG/杜比视界和调速音高，逐标签同帧对照 libass，逐格式与独立实现交换，核查简繁词库、SudachiPy 和社区 Lua/MoonScript 脚本。协作须与 C++ 双端互联，Bridge/MCP 须对真实 GUI 执行。AI 网络调用、移动端键盘、SAF、音频和安装升级还需要对应环境。桌面窄屏截图不能证明 Android 已通过。
