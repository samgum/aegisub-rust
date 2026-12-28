# Android 与音频路径核查

对照 [SGMY 17f9fbf](https://github.com/samgum/Aegisub/tree/17f9fbf) 和 [Rust 1d650fa](https://github.com/samgum/aegisub-rust/tree/1d650fa)。上游没有 Android 工程。下表区分桌面已有行为、Android 新实现以及待验证范围。

| 入口 | 检查基线时暴露的问题 | 现有实现 |
|---|---|---|
| 文件、音频、视频、关键帧、时间码 | Kotlin 有系统选择器，Rust 实际回退到手填路径。缓存路径保存成功也不能证明原文档已经写回 | `android.rs` 调用系统 SAF 选择器。Kotlin 在后台复制到应用专用目录，通过事件队列返回。打开音频与打开视频分开处理，同一 MP4 可以明确选择读音轨 |
| 保存和另存为 | 保存命令可把私有缓存当成最终目的地，错误标记文档已保存 | `android_document.rs` 暂存指定版本，再写入对应的内容提供程序。仅在 URI 写回确认、路径一致、当前版本未改变、格式可无损保存时消除修改标记。协作副本和有损导出保留原关联 |
| Android 启动及恢复 | 启动时仅读取一次临时文件，会错过异步回调。协作 URI 的协议名也不一致 | `MainActivity.kt` 通过内存队列传递 `content://` 和 `aegisub-sync://`。不会把邀请链接写到日志或新建中转文件。外部文档使用系统授权的内容 URI，移除了对任意本地文件路径的外部入口及广域存储读取权限 |
| Android 输入 | winit 0.30 的 Android 分支只处理移动和按键事件，软键盘的组合文本缺少上屏路径 | GameActivity 将提交的编辑增量交给 eframe 的 `raw_input_hook`。组合期间由输入法管理候选，确认后向当前控件提交文本和退格。设备区域设置用于初始化语言 |
| 音频输出 | Rust 只按重绘间隔拉取并丢弃 PCM。桌面还会为同一音源重复打开 CPAL 设备 | `android_audio.rs` 在独立线程提交 PCM16，处理部分写入，按 AudioTrack 播放头与源采样位置同步。暂停、替换音频和退出时停止。桌面复用已打开的设备，headless 测试仅使用共享的 pull 播放器 |
| 视频与关联音频 | `AppContext::load_video` 在 Android 拒绝普通视频。打开桌面视频也未按 `src/project.cpp:445` 自动打开音轨 | Android 系统选择器走 `VideoDecoder.kt`、`ExternalFrameVideoProvider` 和异步帧工作线程。桌面与 Android GUI 根据 `Video/Open Audio` 加载内嵌音频。压缩音频分块解码到临时 PCM 缓存，桌面提供 FFmpeg 解码回退。直接读取 PCM WAV 的路径保留 |
| MKV 轨道 | 自动提示不顾当前编辑内容，视频打开失败时会把 MKV 当字幕加载 | 与 `src/project.cpp:409–439` 对照，已关联文档、非空字幕和未保存更改均阻止自动提示。新文档默认保留当前字幕。显式探测和选轨仍可用 |
| 内嵌关键帧 | 桌面视频默认不扫描关键帧，Android 系统视频没有索引 | 桌面在后台读取 ffprobe 的数据包时间戳和标记，Android 使用单独的 MediaExtractor。按显示顺序建立索引，外部文件优先，关闭外部关键帧后恢复视频索引 |
| 未保存编辑 | 新建、另开文档和关窗缺少统一确认 | `document_guard.rs` 处理 GUI 命令、最近字幕、拖放、Android 分享与系统关闭请求。选择保存后仅在当前版本确实保存时才继续。headless 路径保持直接调用 |
| 音频编辑 | 调用侧遗漏 `src/audio_timing_karaoke.cpp:358` 的右键试听，切分位置固定在字符串中间 | 画布右键或触屏长按播放当前音节，可选 UTF-8 字符切分位置并撤销尚未提交的分割。保存时间码调用实际 v2 写入器 |
| 启动图标 | 原矢量 A 字占位图未使用上游图案 | API 24–25 传统图标与 26+ 自适应图标复用上游 256 像素位图 |

## 验证范围

- [CI 52187021887 的 Android 任务](https://github.com/samgum/aegisub-rust/actions/runs/52187021887/job/161377668804) 编译了 `87bb8b2` 的 Rust 和 Kotlin，并完成 ARM64 测试签名、APK 校验和上传。[同批 Linux 测试](https://github.com/samgum/aegisub-rust/actions/runs/52187021887/job/161377668491) 通过了 SAF 快照和写回确认、共享播放器、磁盘缓存清理及 MP4/AAC 自动打开测试。
- [首轮 API 35 模拟器](https://github.com/samgum/aegisub-rust/actions/runs/52185721655) 成功通过系统选择器打开了包含简体、繁体和假名的字幕。截图暴露了系统栏与界面重叠，测试输入法在聚焦前触发，后续保存与播放步骤未执行。已调整系统边距并将输入法切换延后至真实点击获得焦点。
- [AOSP API 35 x86_64 验收 52190639795](https://github.com/samgum/aegisub-rust/actions/runs/52190639795) 通过。被测 APK 来自 `17f8f00`，测试脚本来自 `772ac22`。验证了安装启动、系统文档选择、点按编辑区、输入法组合和中文提交、原始 ASS 写回后重读、AudioTrack 播放头前进、640 × 360 MP4 彩色帧和首关键帧。原行简体、繁体、假名和英文均保留，只追加了一次“输入成功”。逐张检查了编辑、字幕、频谱和视频四张 1080 × 2400 截图，系统栏未再遮挡应用。该版音频标尺最右侧有半个字符，后续 `547c2c1` 增加了标签宽度判断。该次运行不覆盖此后的提交。
- `android-smoke.yml` 在手动触发时构建独立 x86_64 验收 APK。临时模拟器上的系统文件选择器读取 ASS，脚本点按真实编辑框，专用测试输入法先发拼音组合文本再提交中文。脚本从原始文件重新读取修改，然后验证 AudioTrack 播放头和系统 MP4 解码帧。仅上传 `android-emulator-evidence`，测试输入法及自动指令均不进入普通 APK。
- 桌面测试覆盖保存确认、保存期间继续编辑、协作副本、失败路径、MKV 自动提示、共享 pull 播放器和磁盘缓存取消清理。Linux 测试用 FFmpeg 临时生成 MP4/AAC 并验证自动载入音频。各次运行以对应 Actions 的步骤、截图和产物为准。

## 同一提交重新安装与复测

[API 35 复测 52191059094](https://github.com/samgum/aegisub-rust/actions/runs/52191059094) 在全新模拟器直接编译并安装了 `63603b3` 的 x86_64 测试 APK，驱动与 APK 同版本，未复用早期测试构建。SAF 读写、点按、IME、音频播放头、视频关键帧和可见帧再次通过。已逐张复核四幅截图，音频标尺的末尾残字消失，测试音频与视频状态均已改为中文。[编辑](screenshots/android-edit.png) · [写回后的字幕](screenshots/android-grid.png) · [音频](screenshots/android-audio.png) · [视频](screenshots/android-video.png)

[1b19fc5 的整包复测](https://github.com/samgum/aegisub-rust/actions/runs/52194080707) 同样从源码构建验收 APK，测试驱动与程序同一版本。上述测试全部通过。检查了更新后的四张图、状态标记和保存后的原始 ASS 内容。

## 仍需实测或完善

- x86_64 模拟器的自动化输入法不能代替物理 ARM64 手机上的中文键盘、候选栏、多指手势、系统返回键、音频焦点、蓝牙延迟和听感验证。播放头前进仅证明系统接收并消耗了采样。
- Android 预览按平均帧率定位，限制长边至 1920 像素，颜色转换与格式支持由设备负责。没有证明逐帧 VFR、HDR10、HLG、杜比视界或长片连续播放性能。Android 的命令行及后台桥接视频入口也没有桌面 FFmpeg。
- SAF 导入需要本地镜像空间。URI 关联仅在当前 Activity 生命周期中有效，进程重建后需要重新选择文档。云端提供程序的原子写入能力各异，写入中断时应保留原始副本并检查文档内容。尚未对全部专用工具对话框完成系统文件选择器适配。
- 压缩音频需要足够的磁盘缓存。后台解码完成后才连接音频设备，长片首播前的等待时间与缓存回收仍需在目标设备测量。
