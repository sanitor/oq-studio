# Studio 的 GitHub Actions 验收与发布

## 已在运行

- `Studio CI` 在 PR 和 `master` 的提交上用 GitHub 托管的 macOS 与 Windows 执行 Rust 可移植测试，并审计桌面、移动 E2E 用例的对应关系。最近一次远端 CI 在 `0aa4b9d` 通过。桌面硬件任务已有手动入口，仓库查询时没有注册自托管 runner。 [CI 代码](../.github/workflows/ci.yml) · [远端运行记录](https://github.com/sanitor/oq-studio/actions/runs/48695378770)
- `Studio Release` 已经在 GitHub 上构建并发布 Windows x64 ZIP、macOS arm64 ZIP、Android ARM64 APK 和 iOS/iPadOS ARM64 IPA。版本 tag 必须匹配 `package.json`，发布任务等四个包齐备后才上传。手动从分支运行时可拿到 Actions artifacts，发布 GitHub Release 走版本 tag。 [发布代码](../.github/workflows/release.yml) · [成功运行](https://github.com/sanitor/oq-studio/actions/runs/46855916752) · [四平台预发布](https://github.com/sanitor/oq-studio/releases/tag/v0.22.0-beta.1)

## 四平台 CI

| 平台 | 可放到 GitHub 托管 runner 的检查 | 硬件 E2E |
| --- | --- | --- |
| macOS arm64 | 编译、可移植单测、打包。可先试跑需要开窗的 GPU 冒烟用例，记录实际 Metal 与 VideoToolbox 能力 | 有交互式会话的 Apple Silicon Mac 跑完整用例。可另试 GitHub 的 macOS GPU runner，按实际图形及编解码能力验收 |
| Windows x64 | 编译、可移植单测、打包。可在配有 GPU 的 runner 上试跑 D3D12 冒烟用例 | 有交互式会话的 Windows x64 GPU 机器验证 D3D12、D3D12VA 硬解和硬编码。GitHub 提供 Windows Tesla T4 规格，是否跑得通 Studio 的媒体路径需实测 |
| iOS / iPadOS | Apple Silicon runner 编译真机和模拟器目标。启动已安装的 iOS Simulator，先跑 Rust 测试与小批 E2E，验证 Metal、VideoToolbox 和窗口截图，再扩大覆盖 | 用配有专用 iPhone 或 iPad 的 Mac 跑模拟器遗漏的真机用例。当前 iPhone 模拟器已有 143 条通过、6 条需真机的本地记录 |
| Android ARM64 | Ubuntu runner 用 NDK 构建 ARM64 APK。模拟器冒烟先验 ABI、Vulkan 和解码能力。现有 APK、Rust 测试和打包脚本均以 ARM64 为目标，x86_64 AVD 路线需要额外的构建变体和验证 | 用专用 Android ARM64 真机执行 Rust 测试、完整 E2E 和 4K30 回归，检查 MediaCodec 到 Vulkan 的 GPU 直通与实际帧率 |

托管镜像的可用 Xcode、模拟器及 GPU 规格可在官方清单核对。Android 模拟器的 VM 加速要求镜像 ABI 与宿主 CPU 架构匹配。Windows 与 macOS GPU 规格仍需在 Studio 实测通过后才作为放行条件。 [GitHub 托管镜像](https://github.com/actions/runner-images) · [iOS 模拟器清单](https://github.com/actions/runner-images/blob/main/images/macos/macos-26-arm64-Readme.md) · [GPU runner 规格](https://docs.github.com/en/actions/reference/runners/larger-runners) · [Android 模拟器加速](https://developer.android.com/studio/run/emulator-commandline)

### 接入顺序

1. PR 和 `master` 保留桌面检查，增加 Android APK、iOS 模拟器与真机目标的编译。iOS 托管 runner 先跑单测，再挑导入、编辑、撤销、导出等场景验证模拟器链路。Android 托管模拟器单独验证现有 ARM64 工具链的适配能力，硬件验证用专用设备。
2. 将完整硬件 E2E 放在受控的 runner 池，验证已经审查的提交。这个公开仓库的 PR 走 GitHub 托管 runner。可以在独立私有验收仓库调度自托管机器，checkout 公开仓库的指定提交。跑机与签名分开，真机用设备锁串行调度。 [GitHub 自托管 runner 安全建议](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners)
3. 版本化相机原片／代理、语音、模型等测试素材并校验哈希。已有桌面 `test:video-editor:ui` 需要搭配预览、交付、移动布局、全景、转录及参数专项与其素材，才能覆盖全部 148 个登记场景。移动端脚本支持按精确用例名分片。汇总每个用例的通过、失败和硬件限制，并上传日志、截图、报告与测试提交号。模拟器的 `requires-device` 由真机任务补齐。

### 复用现有入口

| 任务 | 命令 |
| --- | --- |
| 可移植单测与用例对照 | `npm run test:video-editor:portable`、`npm run test:video-editor:mobile:ui -- --audit` |
| 桌面 E2E 主套件 | `npm run test:video-editor:ui` |
| iOS 模拟器 Rust 测试 | `npm run test:video-editor:mobile:unit -- ios <UDID>` |
| iOS 模拟器 E2E | `npm run build:video-editor:mobile -- ios-sim`，再执行 `npm run test:video-editor:mobile:ui -- ios <UDID> <模拟器二进制>` |
| iOS 真机 E2E | `npm run test:video-editor:mobile:ui -- ios-device <设备 ID> <签好的测试 App>` |
| Android 真机 Rust 测试与 E2E | `npm run test:video-editor:mobile:unit -- android <ADB 序列号>`、`npm run test:video-editor:mobile:ui -- android <ADB 序列号> <测试 APK>` |

## 发布放行

采用现有 `Studio Release` 完成构建、签名和四平台上传。当前发布 job 依赖构建和打包 job。接入验收后，可增加按 tag 提交号核对 CI 和硬件 E2E 结论的发布门槛，再上传四个平台的安装包及校验和。Android 延用当前签名密钥，iOS 延用 Apple Development 签名和配套 provisioning profile。iOS 安装覆盖由 profile 中的设备范围决定，其他设备需使用自己的签名和 profile。 [Apple 开发签名和设备分发](https://developer.apple.com/documentation/xcode/distributing-apps-to-your-development-devices)
