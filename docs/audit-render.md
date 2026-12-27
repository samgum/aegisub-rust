# ASS 渲染与超画幅检查

对照基线为 Rust `1d650fa` 与新拉取的 [SGMY C++ 17f9fbf](https://github.com/samgum/Aegisub/tree/17f9fbf)。[上游提供器](https://github.com/samgum/Aegisub/blob/17f9fbf/src/subtitles_provider_libass.cpp) 将脚本、字体附件和指定时刻交给 libass。其 [Meson 配置](https://github.com/samgum/Aegisub/blob/17f9fbf/subprojects/libass.wrap) 指向 libass 0.17.5。Rust 端自行解析、布局和栅格化，需分别核验字形、位置和像素合成。

## 查到的缺口与修复

| 区域 | 基线实际行为 | 当前实现与核查入口 |
| --- | --- | --- |
| 字体 | 系统字体缺失，或选中的西文字体没有对应汉字时，代码按经验宽度画实心矩形。基础测试只检查非空像素 | `provider/face.rs` 先匹配脚本附件、注册字体、系统字体，保留 TTC 面索引。缺字时按字符改用内嵌 Noto Sans CJK SC。实测字形覆盖需检查 cmap、轮廓、非矩形墨迹和不同字符的像素差 |
| 重复加载 | 每次重载脚本都复制并解码额外字体、清空已解析字型 | 字体附件不变时保留字体库。样式测量快照与视频共用字体，修改时分离。解析字体与字形轮廓使用有界 LRU |
| 卡拉 OK | `\kf` / `\K` 对整个音节统一混色 | 以音节中各字符实际前进宽度分配扫色进度，跨样式块延续，在单字内部移动颜色边界。覆盖半程及四分之一程像素测试 |
| 样式编辑器 | egui 比例字体乘固定系数，忽略实际字体、角度、字距和描边 | 仿照[上游预览](https://github.com/samgum/Aegisub/blob/17f9fbf/src/subs_preview.cpp)，使用居中、零边距、禁用自动折行的临时样式，调用实际 ASS 渲染器。按草稿、文字、显示比例、尺寸、文档修订缓存纹理，过大样例按比例缩入预览框 |
| 布局与效果 | 同层普通字幕互相覆盖，X/Y 旋转仅做余弦压缩，边缘模糊与高斯模糊统一为整幅方框滤镜 | 同层无显式定位的行按区域避让。使用[参考投影顺序](https://github.com/libass/libass/blob/0.17.5/libass/ass_render.c#L1225-L1269)变换文字与绘图轮廓。分离高斯滤镜与重复边缘滤镜，滤镜限制至着墨区邻域，统一描边时保留字面清晰 |
| 轮廓与绘图 | 两轴描边取较大值，样条按多段二次曲线近似，扩展点被当成直线 | 按横纵半径分别缩放描边。参照[上游绘图规则](https://github.com/libass/libass/blob/0.17.5/libass/ass_drawing.c#L202-L231)合并样条扩展点，闭合时续接前三个控制点，以三次 Bézier 曲线绘制均匀 B 样条 |
| 播放 | 空字幕时仍分配并扫描整帧，固定字幕逐帧重新解析、布局、绘制 | `provider/overlay.rs` 只缓存最近的字幕时间区间。空档直接返回，静态区间仅混合有墨迹的行，动画区间保留活动行索引并按时刻绘制。跨边界跳转、分辨率变化、脚本修改、字体重载导致缓存失效 |
| 超画幅 | 编辑器与网格均无条件按字符数判断，快速宽度估值还受到纵向缩放影响 | 按配置选用字符计数或视频存储分辨率。输入时估算，停笔 150 ms 后在独立画布比较正常和禁用折行的边界。网格在暂停且无键盘输入时每个界面帧处理至多一个未缓存行。参考[上游双通道检查](https://github.com/samgum/Aegisub/blob/17f9fbf/src/subtitle_overflow.cpp) |

## 可选桌面 libass

基线中的首选项和循环命令只改字符串。现在优先使用配置指定且能够加载当前脚本的后端。动态库缺失、必需符号不齐或启动失败时，界面和配置回退到实际使用的 PureRust。没有编译或捆绑外部原生动态库。

- Linux 通过系统加载器查找 `libass.so.9`。Windows 仅从程序目录加载 `libass-9.dll`，依赖搜索限于程序目录和系统目录。macOS 检查应用包 Frameworks、Apple Silicon 与 Intel Homebrew 路径中的 `libass.9.dylib`。Android 不编译动态加载模块。
- 绑定遵循 [libass 的公共 C 接口](https://github.com/libass/libass/blob/0.17.5/libass/ass.h)。每个原生实例单独管理库、渲染器和轨道。注册脚本字体附件和内嵌 Noto Sans CJK SC。视频、样式预览及单行超画幅测量使用当前渲染器，快速输入时的估算与 Automation 文本度量仍使用纯 Rust。
- Linux CI 显式安装 `libass9`，并在测试中设置 `AEGISUB_REQUIRE_LIBASS=1`。`desktop_libass_renders_bundled_cjk_and_switches_back` 检查混排墨迹、颜色通道、预览图、单行边界、脚本重载、定位绘图和切回纯 Rust。缺少 ABI 时该环境下必须失败。

[e974cf3 的 Linux 运行日志](https://github.com/samgum/aegisub-rust/actions/runs/52188429183/job/161382192430)确认加载了系统 libass 0.17.4，选择 NotoSansCJKsc-Regular，Arial 缺字也回退到内嵌字体。原生切换测试通过。实际 GUI 截图 `01-zh-CN`、`04-style`、`15-video` 和 `26-mobile-video` 中可见双语字幕、汉字和假名样式预览、libass 选择框及窄屏画面。Windows 同一测试允许库不可用时验证回退，不能由此证明 Windows 加载过原生 DLL。macOS 原生动态库路径未实测。

新增附件分组覆盖 OTF、OTC，保留 TTF、TTC、PFB 行为。文件对话框和内存导入路径均使用字体分组，增删附件刷新当前渲染器。格式回归测试核对 ASS 写出和重新读取后的分组、原始文件名与载荷内容，测试载荷是短字节样例。内嵌 Noto 的实际栅格化由独立渲染测试覆盖。[8665f1e 的 Linux 测试日志](https://github.com/samgum/aegisub-rust/actions/runs/52188883170)中这两项均通过。

## 验收边界

- 本地只检查源码、字体文件元数据、语法与差异。编译与 Rust 回归测试由 GitHub Actions 执行。`f8e32a9` 的 [Linux 和 Windows 测试步骤](https://github.com/samgum/aegisub-rust/actions/runs/52185288419)覆盖了无系统字体字形测试、卡拉 OK 扫色和超画幅模式切换。在 [1ecfe49 的 Linux 作业](https://github.com/samgum/aegisub-rust/actions/runs/52186223875)中逐项查到 10 个相关测试均通过，包括样式预览、时间区间缓存、同层避让、透视、滤镜、分轴描边和样条。该作业其后的社区自动化检查失败，整次 CI 未通过。
- 本轮未得到 libass 与纯 Rust 对同一脚本逐帧逐像素的误差报告。复杂文字连写、双向排版、字体特性、竖排、极端透视与多种特效组合仍需实测。内嵌字体不涵盖所有 Unicode 字符，字体回退测试只证明指定样本。
- 极端滤镜参数有执行上限，单行多个不同模糊半径仍共用最强滤镜。按活动字幕区间缓存不等于已经测量出固定帧率，长片解码、硬件和显示上传仍需单独压测。
