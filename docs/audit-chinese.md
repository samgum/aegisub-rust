# 简繁转换对照记录

## 上游依据与数据来源

SGMY [17f9fbf 的对话框实现](https://github.com/samgum/Aegisub/blob/17f9fbf/src/dialog_timing_tools.cpp#L837-L947) 使用 ICU 正反两种转写器，按 ASS 纯文本块分别转换。其 [Meson 依赖锁定文件](https://github.com/samgum/Aegisub/blob/17f9fbf/subprojects/icu.wrap) 指向 ICU 67.1，其他系统安装的 ICU 可能采用不同版本的规则。

[ICU 67.1 注册表](https://github.com/unicode-org/icu/blob/release-67-1/icu4c/source/data/translit/root.txt) 中，Simplified-Traditional 是 Hans-Hant，Traditional-Simplified 是 Hant-Hans，两者分别按正向和逆向使用[同一份 Hans_Hant.txt](https://github.com/unicode-org/icu/blob/release-67-1/icu4c/source/data/translit/Hans_Hant.txt)。原始规则文件与版权头存放于 `assets/icu/Hans_Hant.txt`，使用 `include_str!` 编入程序，转换无需网络或系统 ICU。

- 原始词库文件的 SHA-256 是 `42ff8bc5ee3524be62b61ec8da4fc89f21993bc5f785f52f152b497d3e743ec6`。
- 已按 Meson 中的 SHA-256 核对 ICU 67.1 源码压缩包，再提取 `icu/LICENSE` 为 `assets/icu/LICENSE`。原始文件的 SHA-256 是 `25e21013a7bc2fad735e28c5278a120e4c7f1c327c8c8b9b4df1751748cddbb2`。以上文件散列按 LF 行尾计算。
- [Unicode 许可与版权通知](https://github.com/unicode-org/icu/blob/release-67-1/icu4c/LICENSE#L1-L27)随规则文件一起分发。二次打包时应保留完整的许可文本。规则文件保留原始 Apple、Unicode 及其他贡献者的通知。

## 与基线的差异

Rust `1d650fa` 以手工表和最长词匹配处理所有输入。单字仅有 1,337 个简转繁和 1,385 个繁转简键。例如会把“最后面”改成“最後麵”，未能把“周三”改成“週三”。现按首字索引有序规则，保留双向、单向、原样输出及 7 条条件匹配。前文条件匹配已转换文字，后文条件匹配尚未转换的输入。

| 对照集合 | 参考条目 | 原表与参考一致 | 当前验收方式 |
| --- | ---: | ---: | --- |
| 简转繁单字 | 2,659 | 1,367 | 逐条比较，包括原样输出 |
| 简转繁词组 | 937 | 428 | 保留词组优先级 |
| 繁转简单字 | 2,976 | 1,495 | 分开处理单向和双向映射 |
| 繁转简词组 | 976 | 646 | 检查一对多与异体字 |
| 简转繁整句 | 40 | 19 | 对照显式载入原始规则的 ICU 输出 |
| 繁转简整句 | 40 | 36 | 同一组 40 条输入反向处理 |

原表数据按 `1d650fa` 的键串、首项优先和最长词匹配逻辑用 Python 复算。整句样本是为覆盖简繁歧义、标点、混排、表意文字和 ASS 换行专门编写的回归用例。单字、词组与整句均按字符串完全相同计数。这些结果只衡量和指定规则的一致性，不能推算自然字幕语义准确率。例如[源文件第 239 行](https://github.com/unicode-org/icu/blob/release-67-1/icu4c/source/data/translit/Hans_Hant.txt#L239)将“调干”和“單幹”配为双向规则，反向的“單幹”会变成“调干”。这一结果由系统 ICU 直接复现。本次按上游规则保留该行为。规则还会把“这台机器里”转为“這台機器里”，并会改变引号。人名、地名和地区用词仍须人工判断。

## 可复查的验收

- Windows 自带的 ICU 72.1.0.4 执行已指定的 67.1 规则文件。`python crates/aegisub-tools/tests/verify_icu67.py` 核对了 7,548 个普通映射和 80 条双向整句参考，全部一致。该命令检查参考数据，不运行 Rust。
- Rust 的 `covers_all_icu67_literal_mappings_and_contexts`、`mixed_dialogue_matches_icu_reference_in_both_directions` 和 `converts_selected_style_only_preserving_raw_ass_and_drawing_bytes` 分别核对规则、整句及 ASS 保护行为。[87bb8b2 的 Linux 测试日志](https://github.com/samgum/aegisub-rust/actions/runs/52187021887)中这三项及原有回归测试均通过。这证明指定的 7,548 个普通映射和 80 个整句与参考一致。
- 窗口按上游支持转换方向、全选或已选行、精确样式过滤四个选项。无选择时禁用选中行模式。转换结果列出检查行数、改变行数及改变的纯文本块数。只在实际修改时创建一次撤销记录。未经转换的控制标签采用原始字节回写，避免改写空格或数字格式。
- 规则按每个纯文本块独立处理。若一个词跨越中间的 ASS 标签，转换器不会跨越标签合并词组。UI 的配置写入和重新启动后的读回仍需在应用层检查。
