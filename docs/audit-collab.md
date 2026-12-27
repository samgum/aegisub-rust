# 协作协议与跨实现检查

## 参考版本

固定 [samgum/Aegisub 17f9fbff4611a998ac18282d408c99170cf0d274](https://github.com/samgum/Aegisub/tree/17f9fbff4611a998ac18282d408c99170cf0d274)。只比较消息、字段、数据编码、文档应用与现有库的功能互通。没有接入真实房间、中继服务器或第三方账号。

| 项目 | 比较入口 | 检查范围 |
| --- | --- | --- |
| 二进制帧 | [protocol.cpp](https://github.com/samgum/Aegisub/blob/17f9fbf/libaegisub/collab/protocol.cpp) 与 `src/protocol.rs` | 16 字节网络序帧头，来源和目标 ID、序列号、保留位、广播及排除自身标志 |
| 消息封装 | [上游控制器](https://github.com/samgum/Aegisub/blob/17f9fbf/src/collab_controller.cpp#L1893-L1931) 与 `encode_app_message`、`decode_app_message` | 大于 512 字节且压缩有效时使用 zlib，按已注册的房间密钥封装。两种方向均检查长快照、批量操作和短聊天消息 |
| 会话初始化 | 上游 `WrapRoomKeyForInvite`、`UnwrapRoomKeyFromInvite` 与 `src/crypto.rs` 同名逻辑 | 仅在测试进程内临时生成参数，通过管道交换结果。对照大小写、空格和连字符不同的同一测试房间名称 |
| 编辑操作 | [collab_state.cpp](https://github.com/samgum/Aegisub/blob/17f9fbf/src/collab_state.cpp) 与 `src/state.rs` | 完整快照、十进制字符串形式的 64 位 UID、中文日文、ASS 控制标签、边距、注释、附加数据、插入、删除、字段更新、排序、样式表、脚本信息与附加数据表替换 |
| 成员与行锁 | [permissions.cpp](https://github.com/samgum/Aegisub/blob/17f9fbf/libaegisub/collab/permissions.cpp) 与控制器的 `room_state` | 所有七种默认角色的名称和权限位、锁定行 UID 与成员编号 |

## 可重复的 CI 检查

Linux 作业执行 `bash crates/aegisub-collab/tests/interop.sh`。脚本在运行器的临时目录获取并校验固定提交，使用原版 C++ 协议、加密、权限、Cajun JSON、时间与文档同步源码。直接复用[上游测试支撑文件](https://github.com/samgum/Aegisub/blob/17f9fbf/tests/support/collab_sync_stubs.cpp)以构造无窗口的 ASS 对象。测试支撑替代了部分对象构造、析构及容器辅助逻辑，不测试完整样式解析。

1. `examples/interop.rs` 建立含大整数 UID、非 ASCII 内容和附加数据的测试文档。用正式 Rust 封装函数发送快照、七类操作和聊天信息。
2. `tests/upstream_peer.cpp` 通过标准输入接收帧，调用上游解码、解压、反序列化、`ApplyFullSnapshotToAssFile`、`ApplyOpsToAssFile` 和 `CaptureShadow`。核对应用后的文档散列与同步数据，并用上游 `ComputeInverseOps` 生成撤销批次。
3. C++ 端发回新快照、撤销批次、短聊天和成员状态。Rust 独立解码，同时由 `CollabController::handle_binary_frame` 接收。检查还原后的完整数据结构、修订号、角色权限、锁所有者，以及是否意外请求重新同步。子进程之间用 Base64URL 做管道分隔，应用层字节沿用双方正式接口。

## 验证记录

[e974cf3 的 Linux 作业](https://github.com/samgum/aegisub-rust/actions/runs/52188429183/job/161382192430)在“Exchange encrypted frames and subtitle operations with pinned SGMY C++”步骤成功完成上述双向检查。该轮全量测试另有打轴与 TTML 两项失败，不能据此标记全套 CI 通过。[8665f1e 的后续作业](https://github.com/samgum/aegisub-rust/actions/runs/52188883170)也通过了同一步骤。

## 重复插入与行锁

- 对已有 UID 的插入，[上游文档应用逻辑](https://github.com/samgum/Aegisub/blob/17f9fbf/src/collab_state.cpp#L477-L501)会更新原行所有字段并保留原位置，原 Rust 逻辑直接跳过。现在接收已提交操作时原位替换。参与者提交提案仍需通过原有新增权限检查，原位更新还须通过全字段编辑权限、行锁及冲突校验。撤销恢复原值。先删除再插入的正常移动仍按插入锚点处理。
- 扩展的管道样例由上游 C++ 生成已有 UID 的插入，将不同锚点、角色和边距写入测试文档，验证行序及字段后传回 Rust，对照文档散列和控制器修订号。
- 控制器新增 `set_line_locks`、`line_lock_owner` 和 `document_synced`。参与者发出 `lock_req` 后等主持人广播 `room_state` 才显示锁。Rust 双控制器测试包含同步前拒绝锁定、成员加锁和释放、主持人加锁、只读角色、退出清空待发消息与锁。[7d8477b 的 Linux 作业](https://github.com/samgum/aegisub-rust/actions/runs/52189630388/job/161386029647)明确记录双控制器锁定释放、重复 UID 更新与权限测试和扩展版 C++ 互操作均通过。该轮 Linux、Windows、Android 作业均成功，macOS 按配置跳过。

## 尚未覆盖

- 这是数据层和 Rust 控制器的互操作检查。C++ 适配器直接调用上游函数，未启动 wxWidgets 控制器。没有验证两套真实 GUI 的跨设备登录、邀请服务、长连接断线重连、主机迁移或并发编辑体验。
- 上游包含 `update_room_policy`、`transfer_host` 等控制请求。当前 Rust 控制器启动时可设置房间策略，未找到与上游完全对应的运行时控制消息发送方法。完整 GUI 与原版 GUI 间的主动加锁和跨端释放仍需实机验证。
