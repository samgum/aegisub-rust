# SGMY 3.5.1 对照审计

基线为全新浅克隆 samgum/Aegisub 的 `17f9fbf`（meson.build 3.5.1），Rust 为 `1d650fa`。下列项目记录基线问题，修订与验证证据另列。没有以旧进度、命令数量或对话框布尔值作为验收。

* [文件清单](audit/files.tsv) 覆盖上游 2,121 个 Git 条目，基线 Rust 有 1,069 个，872 个上游对象可找到相同内容。未命中包括已重写的源码。哈希只证明字节相同。
* [命令与绑定](audit/bindings.tsv) 按上游 254 个独立命令、5 个 COMMAND_GROUP 菜单组和 5 组各 16 个最近文件槽展开，共 339 个运行时名称。已有 259 个 CMD_NAME 字面量，其中 5 个是动态名称前缀。展开后与 Rust 运行时名称集合逐项一致。表中同时列出菜单、工具栏、通用及 macOS 快捷键。仍需按上下文逐键实测。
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

## 实际运行与复查

### 视频、字体和排版

对照 [C++ Windows 便携版实跑](https://github.com/samgum/aegisub-rust/actions/runs/52186439845)。便携版来自 SGMY 2026-12-21，校验了该发行包公布的 SHA-256。窗口标题标明构建基线为 92484d75f，和源码审计的 17f9fbf 分开记录。两端都打开了同一份[多语种 ASS](../assets/samples/harbour.ass)。C++ 截图受 Windows 运行器桌面大小限制，右侧和底部的黑区不属于应用内容。

| 阶段 | 观察与整改 |
|---|---|
| [首轮实际出图 3f93ba2](https://github.com/samgum/aegisub-rust/actions/runs/52185998886) | 简繁中文和假名已显示，视频只有约 288×162，黑色图标与深色背景反差不足，英语按钮和 AI 标签保护提示缺字。首选项的导航和内容只露出约两三行。窄屏时长断行，缩放框右侧被裁切。 |
| [第二轮 87bb8b2](https://github.com/samgum/aegisub-rust/actions/runs/52187021887) | 改用近似上游浅色、原图标、竖向音频控制、标尺、表头与行背景。修复横排布局只分配单行高度的问题。实图确认首选项 11 页可以展开，200% 放大有效，触屏预览能看全画面。 |
| [可拖动布局 7d8477b](https://github.com/samgum/aegisub-rust/actions/runs/52189630388) | 视频与行编辑器、媒体与网格之间可拖动分隔线，双击重置。补上 1366×768 和 AI 打轴窗口。发现笔记本模式“帧”换到单独一行、编辑框下方提示需要滚动、音频标尺末端半字。 |
| [复查 547c2c1](https://github.com/samgum/aegisub-rust/actions/runs/52190433352) | 逐张目检 30 个场景，原图选入 README。窄窗口压缩控件间距，笔记本布局增高上区，标尺仅绘制完整时间。1366×768 下时间框和帧选项同排，标签提示可见。 |

复查图组包含 01–03 三种界面语言，04 样式预览，05–11 AI 翻译、语法分析、歌词工作台、振假名、滚动歌词、协作与颜色选择器，12–22 首选项各页，23 放大与平移，24–28 五个触屏标签，29 笔记本布局，30 AI 打轴。截图能证明所示控件的可见状态。协作图为未加入房间的状态，AI 窗口没有填造服务响应。200% 时画面四周会超出视口，使用平移查看，点击适应还原全画幅。

[简中工作区](screenshots/01-zh-CN.png) · [繁中工作区](screenshots/02-zh-TW.png) · [英文工作区](screenshots/03-en.png) · [样式编辑](screenshots/04-style.png) · [放大](screenshots/23-zoom.png) · [窄屏](screenshots/25-mobile-edit.png) · [笔记本](screenshots/29-laptop.png)

### 播放与定位

- 桌面取帧使用持续 FFmpeg 子进程、后台解码与有界缓存。连续步进和小幅前跳复用管道，大幅前跳和未命中的反向跳转重新定位。显示线程保留上一次完整纹理，准备好新帧再上传。手动关键帧优先。MKV 列轨及选轨不再整片读入内存。
- 真实 H.264 参考帧测试逐像素检查连续步进、跳帧、回退和末帧，并检查连续解码沿用同一进程。另有 MP4/AAC 后台音频读取和磁盘缓存回收用例。
- [547c2c1 测量值](audit/playback-547c2c1.json)来自 Ubuntu Xvfb、软件 OpenGL、1920×1080 H.264、24 fps 六秒样片。3.523 秒内记录了 83 次纹理帧号变化，约 23.56 次/秒。首帧 253 毫秒，帧间隔中位数 37.9 毫秒，P95 为 62.4 毫秒。跳至 120、121、120、12、100 帧依次耗时 235、43、37、232、209 毫秒。这是应用纹理更新计时，不能等同于物理显示器呈现时间。没有用户原片、硬件解码、音画同步或长片的同机对照数据。
- [渲染报告](audit-render.md)记录了共享字体、附件、扫色、描边与 Linux 真实 libass 路径。没有全部标签组合的像素级等价证明。

### 命令、协作和文件

- [aa046fe 的调用观测表](audit/dispatch-aa046fe.tsv)来自 [Linux 工作区测试](https://github.com/samgum/aegisub-rust/actions/runs/52190887118/job/161390094847)。逐命令重建隔离上下文，339 个入口中，157 个观察到状态变动，93 个产生对话框或平台请求，80 个最近项目槽逐个验证了目标，5 个为菜单组，2 个验证脚本重载，2 个验证实际媒体内的音轨和字幕轨。队列入列不保证后续交互已通过。工具栏的非分隔命令均查找 16、20、24 和 32 像素图标。
- 新增复制帧到系统剪贴板、桌面新窗口、上下文子菜单、正则选行、未保存文档保护、配置与 MRU 保存、自动备份和恢复逻辑。修正了触屏页错误的工具命令名。配置项的跨平台作用和所有子窗口仍需逐控件检查。
- [MCP 端到端用例](../tests/gui_mcp.py)从真实 Release GUI 的回环控制桥调用 15 个工具，核实文件、字幕行、撤销重做、视频与 PNG。翻译为本地服务模拟，检查标签保护和预演不回写。[AI 局部打轴](../crates/aegisub-app/src/ui/timing_result.rs)固定运行时范围和文档版本，保留注释、区间外原文和普通强制对齐时的特效，支持一次撤销。对 TTML 等毫秒时间使用原始值，避免界外行按厘秒舍入后被移除。这一边界行为与 C++ 整数转换有意区分。
- [协作协议](audit-collab.md)验证真实 C++ 与 Rust 数据通路，另有编辑器到控制器的插入、撤销、重做与无回传循环用例。[字幕格式](audit-formats.md)、[Automation](audit-automation.md)、[ICU 简繁转换](audit-chinese.md)、[Android](audit-android.md)和[打包](audit-packaging.md)各有单独记录。

## 不能签署全面等价的原因

尚无全部控件和快捷键的实机事件录像或自动化结果，尤其是数字小键盘、不同输入法与模态焦点。未验证全部 Windows 和 macOS DPI、长片与 VFR 精度、HDR10/HLG/杜比视界参考显示器、各倍速音高、复杂 ASS 脚本像素一致性、外部 AI 服务、完整 C++ 与 Rust 桌面协作会话、第三方脚本全集、真实平台导入、物理手机和正式发行签名。详见[分项验收表](parity/PARITY_MATRIX.md)。
