# nv-scan-loop — NVIDIA 驱动/naga 误编译复现档案

显微镜渲染器 compute shader 中**以运行时 uniform 值为界的扫描循环**被 NVIDIA 编译链误编译成不终止循环，
导致 Windows TDR / 设备丢失。本目录是独立的证据与复现档案，不进 workspace、不进 CI、不含任何项目私有内容（纹理采样、砖块、atlas 概念已剥离或仅作为死资源存在）。

## 核心结论

**复现成功，且 100% 确定性。** 在本机（RTX 2060 / 驱动 595.71 / Windows / Vulkan / wgpu 30.0.2 / naga 30.0.1）：

- 生产拼装 shader 的**探针 982**（运行时 uniform 界双向扫描）：**每一帧派发都把设备打死**（device-lost），单帧即崩、输入逐帧比特相同也崩；
- 同一 shader 模块的**探针 981**（循环界改为编译期常量，其余逐字节相同）：100/100 帧全部正常完成；
- 更关键的负证据：**手工合成的最小 shader（110 行）携带同样拓扑却不崩**——误编译触发依赖模块级上下文，不是一个纯局部循环形态问题。二分实验记录见下文矩阵，诚实的负结果全部保留在 `variants/`。

watch 验收输出（3 轮，子进程隔离）：

```
CONCLUSION-TABLE
round | control (expected: finished) | crash (expected: device-lost/hang)
    1 | finished exit=0 in 0.9s | device-lost exit=2 in 3.6s
    2 | finished exit=0 in 1.4s | device-lost exit=2 in 4.9s
    3 | finished exit=0 in 1.1s | device-lost exit=2 in 4.5s
```

## 二分提炼出的触发条件

在 2178 行崩溃 shader 上逐项删除/改常量并观察崩溃是否存活（全部实测、可复跑）：

1. 一个运行时 uniform 界的循环 `for (var rank = 0u; rank + 1u < count; rank += 1u)`——**哪怕循环体是平凡死代码**（`measure = measure * 0.5`，不读任何 uniform）——算出 measure；
2. `ideal = min(u32(floor(measure)), count - 1u)`，作为
3. **降序**扫描 `for (var rank = ideal; rank > 0u; rank -= 1u)` 的**起点**；
4. `count` 来自 uniform（运行时值 4）。

逐条否定掉的要素：升序扫描循环（单独存在不触发）、循环体内 uniform 数组动态索引、纹理、atomic、lane/subgroup 机制、marching 状态机、jitter/sobol、外层 strided 像素循环、输入数据（--nojitter 单帧即崩）。**编译期常量化任何一个循环界都能让崩溃消失**（包括保留运行时界探针循环、只常量化 measure 循环的 r5）。

## 运行方法

```powershell
cd reports\nv-scan-loop
cargo build --release

# 完整验收（3 轮 control+crash 对照，子进程隔离，打印结论表）
.\target\release\nv-scan-loop.exe watch --rounds 3

# 单独跑（注意：probe-crash 真的会触发 TDR，屏幕可能闪一下）
.\target\release\nv-scan-loop.exe probe-control --frames 100   # 对照：常量界，全部存活
.\target\release\nv-scan-loop.exe probe-crash --frames 100     # 崩溃：设备丢失于 frame 1
.\target\release\nv-scan-loop.exe probe-crash --frames 1 --nojitter  # 单帧无抖动即崩

# 跑任意变体（bisection 矩阵中的任意一行）
.\target\release\nv-scan-loop.exe probe-crash --shader variants\probe-r14-downonly.wgsl --frames 1
.\target\release\nv-scan-loop.exe probe-control --shader variants\probe-r2-stripped.wgsl --frames 3

# 手工小 harness（负结果，全部存活）
.\target\release\nv-scan-loop.exe crash --frames 1
.\target\release\nv-scan-loop.exe control --frames 1

# strip 工具：删除 cs_main 不可达函数/资源（bisection 用）
.\target\release\nv-scan-loop.exe strip --shader variants\probe-r1-nomarch.wgsl
```

退出码：0=finished、2=device-lost、3=超时未丢设备（挂起签名）、4=其他错误。

## 实测矩阵（本机，RTX 2060 / 595.71，均为 release，关键行复跑 3 次以上）

| 形态 | 文件 | probe-crash(982) | probe-control(981) |
|---|---|---|---|
| 完整拼装 shader 2178 行 | `shaders/probe.wgsl` | **device-lost** | finished（100 帧） |
| r1 仅删 cs_main marching 分支 | `variants/probe-r1-nomarch.wgsl` | device-lost | — |
| r2 死函数全剥离 915 行 | `variants/probe-r2-stripped.wgsl` | device-lost | finished |
| r3 measure  stub 成常量 | `variants/probe-r3-stubmeasure.wgsl` | **finished** | — |
| r4 measure 只留扫描循环骨架 | `variants/probe-r4-scanmeasure.wgsl` | device-lost | finished |
| r5 measure 循环界改常量 8u | `variants/probe-r5-constmeasure.wgsl` | **finished** | — |
| r6s resolve stub + 相机链剥离 773 行 | `variants/probe-r6s.wgsl` | device-lost | — |
| r7s 去 lane 机制 662 行 | `variants/probe-r7s.wgsl` | device-lost | — |
| r8s 去 jitter/sobol 557 行 | `variants/probe-r8s.wgsl` | device-lost | — |
| r11 measure 循环体平凡化 | `variants/probe-r11-trivialmeasure.wgsl` | device-lost | — |
| r12 探针扫描不再读数组元素 | `variants/probe-r12-src.wgsl` | device-lost | finished |
| r13 删升序循环 | `variants/probe-r13-uponly.wgsl` | **finished** | — |
| r14 删降序循环 | `variants/probe-r14-downonly.wgsl` | device-lost | finished |
| r15 降序起点 ideal→count | `variants/probe-r15-downcount.wgsl` | **finished** | — |
| r16 ideal 不依赖 measure | `variants/probe-r16.wgsl` | **finished** | — |
| r17 measure 输出依赖迭代次数 | `variants/probe-r17.wgsl` | device-lost | — |
| r18 扫描界改同值别名表达式 | `variants/probe-r18.wgsl` | device-lost | — |
| r19 去掉外层 strided 循环 | `variants/probe-r19-flat.wgsl` | device-lost | — |

负矩阵（全部 finished，即不崩——这些是诚实的阴性结果）：

| 形态 | 文件 | 结果 |
|---|---|---|
| 手工最小对（110 行，break/continue + 数组索引 + strided） | `shaders/crash.wgsl` / `shaders/control.wgsl` | 均 finished |
| 纯探针 982 骨架（无 break） | `variants/v-skeleton.wgsl` | finished |
| + marching 嵌套生产形态 | `variants/v2-context.wgsl` | finished |
| + 链式索引/atomic/hash 发散 | `variants/v3-context.wgsl` | finished |
| + 合并式 order 扫描（生产中期形态） | `variants/v4-production.wgsl` | finished |
| + 循环内 return（修复前逐字形态） | `variants/v5-verbatim.wgsl` | finished |
| + measure 链 + lanes 完全态 | `variants/v6-strict.wgsl` | finished |
| 合成 distilled 拓扑 ~90 行 | `variants/v7-synth.wgsl` | finished |
| 合成 + 2496B 胖 uniform | `variants/v8c-fatuniform.wgsl` | finished |

解读：触发不仅需要 distilled 的循环拓扑，还需要**模块级上下文**（大 uniform 布局、函数群、寄存器压力、driver JIT 的某些全局决策）——这解释了为什么手写最小复现不崩、而从生产 shader 向下删减到 557 行仍然崩。也因此这份材料的最佳上游形态是：**可执行 harness + 删减链证据 + 探针对照**，而不是一个 100 行的"最小"WGSL。

## 文件清单

| 文件 | 说明 |
|---|---|
| `ISSUE.md` | 英文上游 issue 文本（gfx-rs/wgpu 惯例），含全部证据与矩阵 |
| `probe-excerpt.wgsl` | 981/982 探针分支逐字摘录 + uniform 结构定义 + 提取说明 |
| `march-assembled-backup.wgsl` | target 清理前保全的原始 2178 行拼装 shader（逐字节） |
| `Cargo.toml` / `Cargo.lock` | 独立 workspace（`[workspace]` 防空成员表），依赖只有 `wgpu = "30"`（实解 30.0.2）与 `pollster = "0.4"` |
| `src/main.rs` | harness：`crash/control`（小 harness）+ `probe-crash/probe-control`（生产 shader 直host）+ `watch`（子进程隔离对照）+ `strip`（bisection 工具） |
| `shaders/probe.wgsl` | 正拷贝，首行 `// KEEP ...` 为 harness 绑定提示指令 |
| `shaders/crash.wgsl` / `shaders/control.wgsl` | 手工最小对（负结果，循环界是唯一差异） |
| `variants/` | bisection 全链 + 升级链，每个文件对应矩阵一行 |

## 已知注意事项

- `probe-crash` 触发真实 TDR：屏幕可能短暂黑闪，其他正在使用 GPU 的进程可能一起被重置波及；务必用 watch（子进程隔离）或接受单独进程风险。
- TDR 之后同一台机器上**后续进程的退出码可能异常**（-1）——设备重置的系统级余波，不影响 RESULT 行结论（wgpu 错误路径明确打印 device-lost）。
- uniform 布局在 `probe_frame()` 中手工按字节写入（依赖手工 688 字节或 probe 2496 字节布局），改 shader 结构时需要同步。
- 驱动升级后本复现可能失效——这正是它作为回归证据的价值。
