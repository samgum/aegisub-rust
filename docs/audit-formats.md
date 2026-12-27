# 字幕格式对照审计

基线为 [SGMY 17f9fbf 的格式处理器](https://github.com/samgum/Aegisub/tree/17f9fbf/src) 与 Rust `1d650fa`。按格式注册表统计 12 项。Enhanced LRC 归在 LRC，DFXP 和 Apple Music 扩展归在 TTML，SSA 调用 ASS 读取器。上游按方向分工，MKV 仅读取，STL、Encore 与 TranStation 仅写出。

## 本轮发现和修订

- 短扩展名搭配中文文件名时，注册表检查较长后缀可能截到 UTF-8 字符中间。现在按 ASCII 后缀字节对比，其他字符不参与切片。
- LRC 对 `[ti:中文标题]` 一类元数据直接截取七字节，可能中途崩溃。改用安全的前缀读取，保留无时码文本的元数据。逐字 LRC 读写保留连续时间标记间的空拍。普通行间空隙不足三秒也写结束标记，防止回读时上一行延长。
- TTML 原来会将无时码和声混入主声或丢失，回写会丢失标题、分段、翻译和音译的关联。现保留主声和背景的独立文本，支持段落或嵌套 span 上的 `x-bg`。对照 [W3C TTML1 计时参数](https://www.w3.org/TR/ttml1/#parameter-attribute-tickRate)，补充媒体时间基下的帧、子帧、帧率乘数和 tick 时间。TTML 与 MKV 转入时保留毫秒，不提前截到 ASS 的厘秒精度。翻译及音译需有明确的角色标记，依相同区段和起止时间绑定至此前最近的主声，找不到对应主声时保留为独立可见段落。
- MKV 列轨时按头部跳转，选轨后仍曾整片读入内存。现只读取元数据、块头和选中字幕载荷，复用缓冲区跳过视频、音频与附件。优先显示 IETF 语言标记。明确选择不存在的字幕轨时返回错误，避免导入错误语言。继续执行解压后单帧 16 MiB、轨道 64 MiB 上限。
- STL 的 GSI 声明 CP850，原实现只输出 ASCII。修复扩展拉丁字符，检查字幕编号、总块数和扩展块号容量，防止编号回绕。字节字段和 EBN 分配参照 [EBU Tech 3264 第 10–11 页](https://tech.ebu.ch/docs/tech/tech3264.pdf)。
- SRT 时间行兼容点号小数、制表符和紧邻箭头的时间戳。
- 旧字符集无法表示字幕正文时，在覆盖旧文件前报错。默认 STL 的 ISO 6937 不能表示中文，必须选择接收端支持的编码。TTML、DFXP、TTXT 的 UTF-16 导出使用一致的 XML 声明及字节序标记，XML 后缀识别支持 UTF-16/32 BOM。

## 验收矩阵

[磁盘和跨实现测试](../crates/aegisub-formats/tests/interchange.rs) 由 CI 运行，使用中日文和 ASCII 混排的合成字幕。Linux 还使用 FFmpeg 真实封装和独立解码，Python 标准库独立读取 XML 与二进制字段。

| 格式 | 方向 | 核验内容 |
|---|---|---|
| ASS | 读写 | 中文文件名，磁盘往返，FFmpeg 转 SRT、MKV 保留文本和时间。另区分正常保存与净导出。 |
| SSA | 读写 | V4 样式及事件，磁盘往返与 FFmpeg 独立解码。 |
| SRT | 读写 | 混合毫秒分隔符、空白字符、FFmpeg 解码、与 ASS 同容器双轨提取。 |
| LRC | 读写 | 普通行结束点、中文标签、逐字延迟、音节空拍和首尾标记。 |
| TTML | 读写 | TTML/DFXP 文件往返，XML 解析、标题与分段转义、主声、背景、翻译和音译关联。 |
| Matroska | 读 | 运行 FFmpeg 生成 32×32 无声黑场视频和两个文本字幕轨，检查轨名、轨号、起止时间、错误轨拒绝。另用限制顺序读取的数据源验证可以跳过无关视频包。 |
| EBU STL | 写 | 独立核对 GSI、CP850、TTI 时间码、ISO 6937 基本字符、UTF-8 跨块恢复、终止块与容量边界。 |
| MicroDVD | 读写 | 25 FPS 往返，允许一帧量化差。 |
| Encore | 写 | PAL 编号及 SMPTE 输出，另有 NTSC drop-frame 用例。 |
| TranStation | 写 | SMPTE 起止点、正文和 `SUB[` 结尾。 |
| TTXT | 读写 | 1.1 时间样本及 XML 读取，1.0 单引号文本另有单测。 |
| TXT | 读写 | 混排正文、导出注释和无时码行。 |

## 运行记录

提交 `ebdbc93` 的 [Linux 工作区测试](https://github.com/samgum/aegisub-rust/actions/runs/52188107349/job/161381163593) 和 [Windows 工作区测试](https://github.com/samgum/aegisub-rust/actions/runs/52188107349/job/161381163714) 均通过，Linux 另通过 Clippy。FFmpeg 和 Python 独立读取用例仅在 Linux 执行。此记录覆盖上表的磁盘、双轨、元数据和编码用例。帧与 tick 时间基的首轮检查误用了厘秒舍入值，后改为比较原始毫秒并断言导出时间值。提交 `8665f1e` 的 [Linux 测试](https://github.com/samgum/aegisub-rust/actions/runs/52188883170/job/161383635304) 与 [Windows 测试](https://github.com/samgum/aegisub-rust/actions/runs/52188883170/job/161383635593) 均通过，还覆盖了防止有损覆盖和 UTF-16 XML 往返。

## 证据边界

独立工具在本项目生成的样本上验证读写。尚未使用真实平台导入器、广播设备、专业 Encore/TranStation 工作站或大量影视文件验证。TTML 回写保存字幕语义，会重新编号主声引用并将和声导出为独立段落。TTML 的全部样式、地区、时基和嵌套时序模型尚未验证。非标准 STL UTF-8 模式不保证可被广播设备识别。
