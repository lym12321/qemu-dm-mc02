# QEMU 仿真架构改造与交接

2026-12-25。目标是让同一份固件可换板型、换接线、换物理后端，CLI、Lab 和场景运行时遵守相同的硬件与时间约定。

## 接手先读

- 宿主分支为 `refactor/composable-platform`，基线为 `97bf0c7`。引擎分支为 `dm-mc02/v8.2.2`，基线为 `8aec0cf`。两者共用一个远端。按宿主分支递归检出，确保 `qemu/upstream` 的提交与 `qemu.lock` 一致。
- 分别检查父仓库和子模块的工作树。测试失败先复现并排查实现。修改既有验收条件前，列出原预期、实际结果、依据和拟改内容，取得用户明确同意。保留未经批准的失败并报告。

## 已知基线与验收决定

改造前已用本地 Windows QEMU 实测。DM-MC02 和 STM32H723-EVAL 能进入 QMP prelaunch。STM32H723-MINIMAL 退出码 0xC0000005，板型将 tim8_index 设为 UINT_MAX，但 Machine 无条件取 tim_aux[tim8_index]。默认宿主参数 bmi-spi=2、按口 fdcan1-host-ack=on 均被 QEMU 拒绝。firmware 把 imu-up=0,1,0 原样交给 -machine，逗号被识别为属性分隔符。imu-stationary=on 与串口槽 0 同时存在会被拒绝，影响仅注入 ADC 的场景。

FDCAN 前一轮已修复队满重试、重连 ACK、槽位复用、最早截止时间及快照校验。Windows 单测基线为控制器 27 项、Message RAM 5 项。更早一次放宽检查后的 25 项结果作废。此基线不能证明总线交付时序正确。

用户已批准 FDCAN 取消、SPI2 PINC、GPIO 复位和 EXTI 屏蔽四组调整，结果见进度记录。legacy worker 传入 4 个电机、模型仅 1 个执行器时现有测试要求 1 个反馈，保留该入口行为。

## 实施顺序和验收

进度以文末实测记录和当前工作树为准。路径以项目根目录为基准，C 代码位于 `qemu/upstream/hw/arm/`，宿主位于 `crates/sim-host/src/`。

| 优先级 | 改动与归属 | 验收方法 |
| --- | --- | --- |
| P0-1 | 统一 board_launch、firmware、lab、profile、config/scene 的启动参数。以 dm_mc02_board.c 为板型事实来源，按板型声明端口、QOM 名称及能力。保留全局 ACK 并支持逐口策略。 | 三板型分别检查 QMP 状态、board-state、复位及退出。验证宿主实际生成的命令。EVAL 两路 UART、一路 FDCAN，MINIMAL 不提供虚构的板载设备。 |
| P0-2 | dm_mc02.c 拆开 SoC 初始化、板级接线和 host 观察。按实际设备挂载 TIM8、LED、按键、BMI088、Flash，检查缺省引脚和 IRQ。 | MINIMAL 可启动、复位、读取状态。正常板型行为由 board-profile smoke 和真实 ELF 回归。 |
| P0-3 | dm_mc02_dma.c、dm_mc02_board.c 和 Machine 复用 DMAMUX request、PAR、方向匹配，去掉固定 UART Stream 唤醒表。 | 换合法 Stream，先收数据再启 DMA，核对 UART、SPI 和 ADC，检查无关 Stream 不消费请求。 |
| P0-4 | dm_mc02_fdcan.c 管寄存器、请求、重发和取消。总线管仲裁、占用、ACK 和交付，chardev 管缓冲与重连。评估仅测试用的 dm_mc02_can_medium.c，跨机器由共享总线仲裁。 | 原单测和原 smoke 均运行，检查取消、重复帧、无 ACK、总线隔离与多机竞争。取消时序已验证，多机竞争待测。 |
| P1-1 | sim-core/src/runtime.rs 在 machine request 前预检所有 Stepper，physics/joints.rs 预检驱动超时产生的子区间。 | 1 ms Gazebo tick 遇 1.5 ms 输入应在 QEMU 推进前拒绝。检查多机、暂停、复位及错误清理。 |
| P1-2 | 解耦 IMU 输入源与传感器 ODR。静态向量、外部运动与 ADC 各自选择来源，保留外部样本时间戳及消费回执。 | 静止、倾斜、外部输入、ADC 并用，检查 800/1000 Hz DRDY、FIFO、关电和复位。 |
| P1-3 | physics/factory.rs 通过 JointDriveBinding 验证关节和独占性，移出 M3508 特判。 | mixed_drivers、重复关节、未知关节、力矩上限及超时分段。 |
| P1-4 | 设备负责配置、验证和创建，场景负责节点和连线。复用 Factory 与强类型枚举。 | 原 YAML、别名、错误信息及 feature 组合回归。 |
| P2-1 | Worker 和 Lab 复用设备绑定、启动参数和调度。保持 legacy 协议、编号和精确 dt，逐步去掉重复时钟。 | worker_engine、录制回放、Lab 和场景运行同一份配置，比较命令、采样和复位。 |
| P2-2 | 看门狗由同一所有者管理复位注册与回收。SPI 独立与 BMI088 组合快照复用纯校验，校验成功后恢复 timer 和 IRQ。 | 看门狗、SPI、BMI088 组合及无效快照单测。 |
| P2-3 | tools 和发布工作流绑定源码版本、构建选项、实际二进制和运行依赖。 | 旧二进制与新源码混装应被发现。在干净系统验证最终包，分开记录 Windows 与 Linux 结果。 |

## 本地验证入口

在项目根目录的 PowerShell 中使用当前构建树。以下为命令示例，执行结果另记。QMP 逐条发送 qmp_capabilities、query-status、qom-get /machine board-state、system_reset、quit，读到响应再发下一条。进程设置超时，只关闭自己启动的实例。

```powershell
$env:Path = 'D:/Environment/msys64/mingw64/bin;' + $env:Path
ninja -C build/qemu qemu-system-arm.exe tests/unit/test-dm-fdcan-vmstate.exe tests/unit/test-dm-fdcan-msg-ram-link.exe
./build/qemu/tests/unit/test-dm-fdcan-vmstate.exe
./build/qemu/tests/unit/test-dm-fdcan-msg-ram-link.exe
./build/qemu/qemu-system-arm.exe -machine dm-mc02,board-profile=STM32H723-MINIMAL -display none -nodefaults -S -qmp stdio
git diff --check
git -C qemu/upstream diff --check
```

Rust 入口为 cargo test -p sim-core，以及 sim-host 的 windows-lab、simulation、devices、scene、worker 等适用 feature。Linux 专用 machine、Gazebo、MuJoCo 和 Bash smoke 另行验证。不要用旧 target/release/sim.exe 代替当前源码验证。Linux 可用 tools/run-board-profile-smoke.sh、run-fdcan-smoke.sh、run-dma-smoke.sh、run-spi2-dma-smoke.sh 和 run-bmi088-smoke.sh。

## 进度记录

### 2026-12-25 本地 Windows 工作树

四组调整已获批准并完成回归。

1. **FDCAN 取消**。原固件报告取消成功，宿主却收到两次 0x123。配置 NBTP 或 DBTP 后，TXBAR 现在用 tx_retry_at_ns 排定首次发送，到期再向 CAN bus 和 chardev 交付并判断 ACK。到期前 TXBCR 清除请求，两端都收不到该帧。保留原 1 ms 近似帧时长、零时序配置的立即发送和旧 v4 快照已获 ACK 的完成路径。单测检查提交和取消后均为零次交付、重新提交到期后恰好一次、槽位复用和交错截止时间。原 FDCAN 固件在 Windows TCP/QMP 下实测依次收到 0x123、0x456，TEC=0，非法帧过滤、经典帧 IRQ、64 字节 FD、越界补零、优先级过滤及 5 V 断电恢复通过。共享总线仲裁与多机验证仍待完成。
2. **SPI2 PINC**。原单字节写沿用 TSIZE=2，宽访问按 RM0468 §55.4.13 打包，寄存器 0x10 读回 0。固件已改为单字节 TSIZE=1，PINC 段清 Stream4 标志、设置 TSIZE=2 和 TXDMAEN，启动后等待 NDTR 清零，再关闭 Stream。超时计数避免无符号下溢。原脚本的 ID、标志、地址和 PINC 断言均保留，RESULT[11:13] 由 0、0 恢复为 0xa5、2。
3. **GPIO 复位**。两个 reset QTest 先断言 GPIOA_PUPDR 复位为 0x64000000，再分别清 PA13、PA15 上拉，采样值符合 0x8080 和 0x2001。GPIOH_MODER 按模拟模式检查 0xffffffff。按键边沿前显式使能 IMR。
4. **EXTI 屏蔽**。按 RM0468 Rev3 p.743，CPU 和 GPIO/EXTI 联动测试检查屏蔽时 PR1 为 0，解屏蔽后无补发，再产生下降沿验证 PR1=0x8000、IRQ、再屏蔽和 W1C。

### 已落地及验证范围

- P0-1、P0-2、P1-2 已接通板型选择、逐口 ACK、可选 TIM8 和板载状态、静态 IMU 与 co-sim 的独立选择。三板型使用新构建的 qemu-system-arm.exe 经 QMP 查询 prelaunch，复位前后读取 board-state 并正常退出。MINIMAL 无 LED 和 key。其余两板同时使用 -serial null、imu-stationary=on、imu-up=0:1:0、fdcan1-host-ack=on，读回方向和 ACK 正确。尚需实测 ADC 输入和 DRDY，并核对每个宿主入口生成的命令。板型能力仍在 C 与 Rust 各有一份，Machine 的 SoC 装配与观察逻辑尚未完全拆开。
- P0-3 已删除 UART 固定控制器选项。单次、批量、合并批量和 pending 查询共用 DMAMUX1 路由，按 request 和 PAR 选候选，再按 EN、NDTR、优先级及 Stream 编号仲裁。跨控制器重复配置暂定 DMA1 优先，批内选定一个控制器。方向参与唤醒，仲裁仍只检查方向属于 P2M/M2P。后续核对反向误配置、跨控制器重复请求和 WS2812 观察路径的固定 Stream。
- UART TX 以 FIFO 剩余空间限制批量并在腾出空间后继续请求。独立 USART1 探针先收 P，再启 RX Stream5 和 TX Stream7。修复前 DMA1 仅收 4116 或 4136 字节，DMA2 收 0。修复后 DMA1、DMA2 各在 endpoint 开关两态完整收发，5000 字节逐字节正确，NDTR 清零。原 UART DMA 和仲裁固件经 TCP 验证，顺序 CDAB，RX 为 0x7a79、0x7877。
- Windows QMP 运行 ADC1、修正后的 SPI2 固件及 tmp/ 下独立的 DMA2 探针，两种 endpoint 均验证。ADC1 两控制器均得到 0100、0200、0100、0200 和 HT/TC 0x00300000。SPI2 四种组合均读到 ID 0x0f 和 PINC 结果 0xa5、2。
- EXTI 按 RM0468 §20.6.20 在 RTSR1/FTSR1 改变时只清对应 PR1 位并刷新 IRQ。tmp/arch-exti-sense.c 验证屏蔽、软件触发、局部字节改写和下降沿切换，PR1 依次为 0、0x303、0x103、0x101。原 EXTI 固件经 QMP 验证按键与重映射，计数 1 → 2 → 4，最终 DONE。
- P1-1、P1-3、P1-4、P2-1 已加入组件步进预检、关节声明与绑定比对、DJI 配置和工厂拆分。Worker 仍按模型执行器数截断，策略和输出数组按实际绑定数分配。sim-core 16 项通过，含输入切分到非法时间点时阻止 machine request 的新增回归。Windows sim-host 库和集成测试 154 项通过。全目标构建受 examples/firmware_dji.rs 第 14 行 std::os::unix 限制。Linux 下应补跑完整命令、MuJoCo、Gazebo、machine 和多机仿真。
- P2-2 看门狗复位与释放归 Machine 管，SPI 单体和组合快照复用校验。Windows 14 个单测程序 87/87，10 个 QTest 程序 153/153。QTest 分布为 ADC 82、UART 4、TIM 23、IWDG 7、WWDG 6、reset 9、CPU 15、memory 5、USB 1、FMC 1。Windows 适配使用原生 socket、进程引号、GLib 文件头及已有 dm_test_truncate。Linux shell smoke 尚待执行。
- P2-3 新增 tools/write-release-build-id.py 和 CI 发布清单校验。发布 CLI 要求清单，开发快照与直接调用 package() 可不传。清单能检查记录后替换二进制的情况，生成前混入旧二进制仍需通过干净构建规避。Python 打包测试及干净消费者镜像未运行。tests/test_native_package.py 的临时树缺少 Renode、USB/IP 和 xterm 许可证文件，Windows scope 预期也缺 USB/IP，需先复现并按验收规则处理。

Windows 宿主复测命令为 cargo test -p sim-host --features windows-lab,simulation,devices,scene,worker --no-fail-fast --lib --tests。全目标运行去掉 --lib --tests。日志位于本机 tmp/arch-*.log。交接前检查 git diff --check 与 git -C qemu/upstream diff --check，并单独审查未跟踪的源码和本文件。
