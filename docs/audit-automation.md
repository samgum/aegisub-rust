# Automation 4 对照与验证

基线为 [SGMY 17f9fbf](https://github.com/samgum/Aegisub/tree/17f9fbf/automation) 与 Rust `1d650fa`。逐文件比对 Git 对象后，七份 autoload 源码和十八份 automation 测试夹具一致。基线把加载测试和部分执行场景放在一起，未运行 `kara-templater.lua` 的两个回调，也未调用 Clean Tags 宏。原 GUI 的导出窗口只创建内置过滤器，按名称排序后执行，忽略 Lua 过滤器。宏使用的文字宽度按 ASCII 和非 ASCII 两档估算。

## 上游脚本的执行证据

[Linux 测试日志](https://github.com/samgum/aegisub-rust/actions/runs/52185288419/job/161372055453) 和 [Windows 测试日志](https://github.com/samgum/aegisub-rust/actions/runs/52185288419/job/161372055830) 中以下用例通过。该次构建的其他步骤另有失败，不能据此把整条工作流标记为通过。

| 原始 autoload 文件 | 执行场景 | 测试位置 |
|---|---|---|
| `strip-tags.lua` | 移除选区标签，保留其他行 | [lib.rs](../crates/aegisub-automation/src/lib.rs) |
| `macro-1-edgeblur.lua` | 跨行选择及插入边缘模糊 | 同上 |
| `macro-2-mkfullwitdh.lua` | 保留 ASS 标签并转换全角 | 同上 |
| `karaoke-auto-leadin.lua` | 选择数量校验、前移起始时间及插入起唱空拍 | 同上 |
| `select-overlaps.moon` | 实际编译执行，乱序时间、选区、相接边界、注释与返回行 | 同上 |
| `cleantags-autoload.lua` | 宏与导出过滤器分别运行，检查标签合并、注释保留与撤销点 | 同上及 [autoload.rs](../crates/aegisub-automation/tests/autoload.rs) |
| `kara-templater.lua` | 正负校验、宏、代码表达式、音节时间、振假名样式、重复导出替换旧特效、异常回滚、九种 retime 共 27 条输出 | [autoload.rs](../crates/aegisub-automation/tests/autoload.rs) 和 [upstream.rs](../crates/aegisub-automation/tests/upstream.rs) |

上游 `test-furi.lua` 在 `furi-test.ass` 上实际分解和布局，验证多次高亮、振假名数量、样式和位置标签。`basic-export-test.lua` 及 `config-dialog-test.lua` 另验音节边界和过滤器参数。命令宿主的 `text_extents` 改用预览渲染器的字体快照。实测混排样本的四项度量与同一渲染器一致，尚未与 C++ 的字体引擎逐字比较。

## 管理器与导出

[管理器及导出链](../crates/aegisub-app/src/ui/dialogs_standard/automation.rs) 提供 Lua 和 MoonScript 文件选择、本地脚本去重、移除、单项重载、错误展示和宏校验。导出窗口合并内置及脚本过滤器，初始按优先级排序，允许上移、下移、全选和全不选。配置函数生成的控件可编辑。勾选、顺序、编码与已选脚本参数通过 ASS 项目属性保存。导出先处理文档副本，脚本取消或报错会中止写出。新增回归测试核查局部重载、移除、同名过滤器、顺序、参数恢复和取消。

## 社区脚本验收范围

Linux 在打包后调用 [校验脚本](../crates/aegisub-automation/tests/community.sh) 和 [兼容性例程](../crates/aegisub-automation/examples/community_compat.rs)。逐行检查了 [unanimated iBus 固定版本](https://github.com/unanimated/luaegisub/blob/ade40a212b0aef2689f0504654e47c310173ad89/ua.iBus.lua) 与 [Daiz CPS Calculator 固定版本](https://github.com/Daiz/AegisubMacros/blob/2a7b04da204533e9011d7102d1721dacb5760d4f/cpscalc.lua)。运行前校验 SHA-256，源码不进入发行包。网络不可用时输出警告并跳过该项。判断是否实际通过，应核对日志中两条脚本的结果。iBus 走无 DependencyControl 的注册分支。CPS Calculator 仅检验该脚本自己的 ASCII 计数规则和效果栏写回。

[Linux b0f744d 运行记录](https://github.com/samgum/aegisub-rust/actions/runs/52186440132/job/161375782131) 确认两份脚本的校验与实际运行均已完成。四种格式切换都分别开关了一次，CPS 计算、超限警告、效果栏清理及撤销标签均通过。该次另通过过滤器顺序、传参、重开恢复和本地重载移除测试。

本组用例不覆盖任意社区模块、完整 MoonScript 语法、LuaJIT FFI 和 DependencyControl。脚本具有本机代码执行能力，仅加载可信来源。运行时宏的交互式弹窗、文件读写选择器与导出配置函数属于不同路径，需分别验证。

## 运行中交互

[桌面与触摸界面的宏任务](../crates/aegisub-app/src/ui/dialogs_standard/script_task.rs) 保留每个脚本已加载的 Lua VM，在工作线程执行宏，使用回复通道把参数窗口交给主线程。默认和自定义按钮、取消、进度、日志、十种参数类型和桌面文件选择由 GUI 处理。宏操作文档副本，只有成功修改后才生成撤销点。纯选择操作不会把文件标为已修改。用户停止脚本后会丢弃其结果，长任务仍需主动响应取消。文件对话框使用桌面原生选择器，Android 的宏文件选择尚未接入 SAF。[Linux 87bb8b2 运行记录](https://github.com/samgum/aegisub-rust/actions/runs/52187021887/job/161377668491) 确认工作线程会等待答复，取消不修改文档，确认才写回，且可以撤销。该项通过通道模拟用户答复。控件采用自适应布局，尚未逐项比对 wx 的跨行、跨列尺寸。
