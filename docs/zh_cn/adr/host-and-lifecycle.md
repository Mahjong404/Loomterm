# 双宿主、生命周期与持久化

简体中文 · [English](../../en_us/adr/host-and-lifecycle.md) · [返回 ADR 索引](README.md)

## 由用户级宿主持有工作终端并按本地端点识别实例

GUI 或自动化调用者退出属于连接生命周期。Service / Daemon 持有唯一 PTY、解析器和工作进程，使 Detach 保留真实 Shell 状态；按需启动与空闲退出控制常驻成本，普通启动无需登录自启配置。外部终止后的可靠性重点在于恢复工作环境与任务。[生命周期](../architecture.md#7-daemon-生命周期)

启动者通过同用户控制端点读取就绪状态和随机生成的实例 ID。Windows 持续持有首命名管道实例，Unix 使用独占文件锁保护 Socket 绑定及清理，由 OS 持有资源仲裁并发启动、退出与崩溃恢复。Terminal ID 携带所属实例标识，退出完成由已有 Runtime Worker 唤醒 Registry。

## 分开验证 Windows 服务功能与进程独立性

受控实验表明，Job 成员关系与 Shell 能否跨 Client 退出保留状态是不同问题：仍在普通 Job 中的 Shell 可跨 Client 退出保留变量和目录，而 Kill-on-close Job 在最后一个句柄关闭时会终止成员，且多层嵌套下显式脱离后仍可能归属祖先 Job。[Windows Job](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) · [WezTerm 启动源码](https://github.com/wezterm/wezterm/blob/20240203-110809-5046fc22/wezterm-mux-server/src/main.rs#L145-L154)

Loomterm 优先复用同用户已就绪实例；创建后台实例时根据直接所属 Job 权限优先尝试脱离，查询失败或被系统拒绝时允许普通后台创建。统一启动与状态契约聚焦实例身份、就绪与连接结果，同时保留 ConPTY 关闭、排水、回收顺序及 Handoff 所有权。[Herdr CLI](https://github.com/herdrdev/herdr/blob/e8d7d9705a7a2c89cef4dd42079379f05685af87/src/platform/windows.rs#L1656-L1701) · [Herdr Core](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/platform/windows.rs#L574-L674) · [ExecGroup](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/platform/windows_exec.rs#L124-L176)

Windows 启动使用 `CreateProcessW` 禁用句柄继承，防止后台宿主持有启动者的输出管道导致 CLI 调用方读不到 EOF。

## 双宿主（Local / Service）独占锁与模式切换

同一环境内只有持有独占锁的实例接受工作；在线实例保留路由权。策略变更仅记录期望运行模式：Local 拒绝新建工作并等待用户结束既有工作，Service 在交互端分离后继续运行，待释放锁后才按新模式启动。没有在线实例时，Desktop 按策略在进程内打开 Local 或按需启动 Service。

Local 与 Service 共用准入、回执、布局事务与排水状态机。关机通知由普通隐藏顶层窗口或 Unix 信号转交宿主排水。无窗口 Local 测试驱动 `loom-local-harness` 仅用于验证，不随发行包交付。

*替代说明：本契约整合了 R1/R2 过渡期的独立版本化无头端点约定；旧版数据根在创建锁文件前直接拒绝，旧 Daemon 宿主仅在历史暂存路径保留兼容。*

## 环境身份、持久化与故障恢复

- **工作 ID 与布局持久化**：实例在启动成功时连续登记工作 ID，明确区分从未签发、已淘汰与跨代结果。先跟踪进程，再提交布局；布局由持锁 Provider 单一写入，提交时同时复核环境头与布局头，并校验 `expected_layout_rev`。持久化失败时保留内存中的活对象与未落盘布局，回执携带终端 ID、`layout_saved=false` 与存储错误。停止确认与进程退出分开记账，恢复可持久布局只保存启动信息，绝不自动重放历史命令。
- **环境搬迁与重做恢复**：搬迁保留环境身份；确认复制后，写入者先落重做记录，再清除副本的启动器登记，并为两个文档提交同一新环境 ID。只读探测遇到未完成事务返回 `StartUnknown`。Desktop 冷启动可在启动锁与写入锁保护下继续重做；恢复前核对文档头与已发布内容，遇到任何独立变更均保留现场。强制退出仅在无幸存工作时允许保留未结算标记。
- **策略原子更新与残稿保护**：策略由持 `.lock` 的 Provider 比对策略修订号与文件摘要后原子替换，仅授权字段变化才推进 `auth_epoch`。解析失败时，冷启动采用受限策略、在线实例保留上次有效快照，两者均阻断业务 CLI 并保留残稿。

## Windows COM Handoff 接管与系统托盘

系统 COM 激活可能早于 GUI。中继优先选择在线实例（且只向经核实的同安装宿主交接，Service 从已验证中继复制六个 ConPTY 句柄）：离线 Local 通过 `--handoff-launch` 启动 Desktop，待权威实例就绪后移交句柄；Service 接管后尝试激活或启动 Desktop，启动失败时工作仍保留。接管的进程与句柄不进入持久化布局。隔离实验按数据根派生私有 CLSID，使用跨进程 COM 且不改系统默认终端注册；用户可撤回由当前安装注册的默认终端选择。[持久化与系统集成](../architecture.md#10-持久化与系统集成)

Windows Service 在关机通知窗口线程上管理 Shell 托盘图标。`service_ui.show_tray_icon` 默认关闭，显隐独立于工作数量与桌面连接；菜单支持打开桌面、查看活跃工作数和请求完全退出，关闭图标保留 Service，停服时移除图标。其他平台不提供 Win32 托盘与 COM 集成。
