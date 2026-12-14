# Studio 的 GitHub Actions 验收与发布

公开仓库的自动验证使用 GitHub 标准托管 runner。PR、`master` 提交和版本发布使用同一份 CI。 [GitHub 托管 runner 与计费](https://docs.github.com/en/actions/how-tos/write-workflows/choose-where-workflows-run/choose-the-runner-for-a-job) · [Studio CI](../.github/workflows/ci.yml)

## 自动验证

| 平台 | 每次 CI 执行的检查 | 运行环境 |
| --- | --- | --- |
| macOS arm64 | 可移植 Rust 单测、E2E 对照审计、原生窗口 E2E | GitHub 托管 macOS |
| Windows x64 | 可移植 Rust 单测、E2E 对照审计、原生窗口 E2E | GitHub 托管 Windows |
| iOS | 模拟器目标的 Rust 单测、原生 App E2E | GitHub 托管 Apple Silicon 和 iPhone Simulator |
| Android | x86_64 目标的 Rust 单测、原生 APK E2E | GitHub 托管 Ubuntu、Android 35 AVD、KVM 和 SwiftShader |

桌面 E2E 验证空项目的导出限制、序列设置、保存及重新打开。移动 E2E 复用用例目录中的序列设置。iOS 另验收无素材标题编辑、撤销及导出，Android 另验收静帧分割、撤销及导出参数校验。审计核对桌面 148 个用例均有移动适配，另登记 1 个移动交互专项。Actions 中的 E2E 报告记录实际执行结果，日志和截图保留 7 天。

Windows 和 Android 托管 E2E 可以在测试构建中使用软件图形适配器。Windows 托管测试验证窗口交互和项目持久化，GPU 预览由硬件套件验收。Android 模拟器 APK 仅供测试。发布使用签名的 ARM64 APK 和完整的安卓编解码组件。iOS 发布使用独立的 ARM64 真机编译和签名。移动模拟器运行 Rust 测试默认集合，带有 `#[ignore]` 的硬件及额外素材用例由专项验收执行。 [GitHub 托管镜像](https://github.com/actions/runner-images) · [Android 模拟器加速](https://developer.android.com/studio/run/emulator-commandline)

## 完整套件与真机

硬解、编解码 GPU 直通、8K 播放帧率、HDR 输出、原始全景素材及模型推理需要相应设备或测试资料。下面是可在具备相应环境后直接运行的入口。

| 任务 | 命令 |
| --- | --- |
| 桌面硬件单测和 E2E | `npm run test:video-editor`、`npm run test:video-editor:ui`，根据场景另跑预览、交付、全景、转录和参数专项 |
| iOS 模拟器完整 E2E | `npm run build:video-editor:mobile -- ios-sim`，再运行 `npm run test:video-editor:mobile:ui -- ios <UDID> <模拟器二进制>` |
| iOS 真机 E2E | `npm run test:video-editor:mobile:ui -- ios-device <设备 ID> <签好的测试 App>` |
| Android 真机 Rust 单测与 E2E | `npm run test:video-editor:mobile:unit -- android <ADB 序列号>`、`npm run test:video-editor:mobile:ui -- android <ADB 序列号> <测试 APK>` |

桌面硬件任务在 `master` 手动运行 `Studio CI` 并选择 `hardware` 后启用，需要已配置的 macOS 和 Windows runner，两者均带有 `openquartz-video-gpu` 标签。公开仓库若要持续调度带真机的自托管 runner，可在独立私有验收仓库按提交 SHA 检出 Studio，并让设备串行运行。 [GitHub 自托管 runner 安全建议](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners)

## 发布

[Studio Release](../.github/workflows/release.yml) 在四平台打包的同时验证同一提交的 CI。Windows x64 ZIP、macOS arm64 ZIP、Android ARM64 APK 和 iOS/iPadOS ARM64 IPA 齐备并通过验证后，版本 tag 才会发布。版本 tag 必须与 `package.json` 一致。对分支手动运行发布流程可从 Actions 下载四个包，GitHub Release 维持原状。Actions 的临时安装包保留 1 天，正式版本从 GitHub Releases 下载。 [已有四平台版本](https://github.com/sanitor/oq-studio/releases/tag/v0.22.0-beta.1)

Android 沿用仓库现有的签名密钥。iOS IPA 沿用 Apple Development 签名和 provisioning profile。安装范围取决于 profile 授权的设备，其他设备需要用自己的证书和 profile 重新签名。 [Apple 开发签名和设备分发](https://developer.apple.com/documentation/xcode/distributing-apps-to-your-development-devices)

Apple 免费 Personal Team 的 provisioning profile 在签发 7 天后到期。发布前用已登录的 Xcode 为 `org.openquartz.studio` 更新开发 profile，确认覆盖当前签名证书和预期设备，再用 `base64 -i <profile> | gh secret set STUDIO_IOS_PROFILE_BASE64` 更新仓库密钥。GitHub runner 使用仓库密钥签名。 [Apple 免费账号、Personal Team 和签名有效期](https://developer.apple.com/help/account/basics/about-your-developer-account/)
