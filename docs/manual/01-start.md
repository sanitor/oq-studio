# 01 安装、工作区与入门

[返回目录](README.md)

## 安装与第一次启动

| 平台 | 安装 | 媒体路径 |
| --- | --- | --- |
| Windows x64 | 下载 Windows ZIP，解压整个压缩包，在解压目录运行 `open_quartz_video_editor.exe`。同目录的运行库随应用使用。 | Direct3D 12 和 D3D12VA |
| macOS Apple Silicon | 下载 macOS ZIP，解压后打开 `OpenQuartz Studio.app`。 | Metal 和 VideoToolbox |
| iOS / iPadOS 17 及以上 | 安装适用于设备的 IPA。发布的 IPA 使用 Apple Development 签名。设备需在描述文件授权范围内，或由安装方使用自己的开发证书和描述文件重签。 | Metal 和 VideoToolbox |
| Android 10 及以上，ARM64 | 下载签名 APK 并在设备上打开，按系统提示完成安装。 | Vulkan 和 MediaCodec |

各平台安装包按版本发布。视频导入、HDR、编码和大分辨率持续播放依赖设备、驱动及素材规格。建议先用同一台设备实际播放与导出目标格式的短样片。[Studio Releases](https://github.com/sanitor/oq-studio/releases)

从源码启动时，在仓库根目录运行 `npm ci` 和 `npm run dev:video-editor`。加上 `-- --project /absolute/path/edit.oqvideo.json` 可直接打开工程。桌面构建要求和移动打包入口见 [仓库 README](../../README.md#build-from-source) 与 [移动端开发说明](../../apps/open_quartz_video_editor/MOBILE_UI_DESIGN.md#移动端测试)。

## 完成第一次剪辑

1. 打开 Studio，进入 **Edit**。在 **Sequence settings** 设置目标宽、高及帧率。横版 1080p 可以用 1920 × 1080，竖版用 1080 × 1920。素材与序列帧率不同时，序列以自己的帧率放置和取帧。
2. 点击 **Import media**，选择一段本地视频。选中素材后先看看源监视器是否正常。点素材卡的 **+** 或 **Add selected media** 将它加入时间线。
3. 点时间线标尺定位，选中片段后拖动两侧剪短，或在播放头点击 **Split**。选中多余部分后删除。删除留下的空段会显示黑画面，可把后续片段拖到切点，或使用 **Ripple delete**。
4. 点击 **Play** 看成片监视器，暂停后用上一帧和下一帧检查切点。用 **Save as** 保存 `.oqvideo.json` 工程。
5. 点击 **Export**，保持 **Match sequence** 和 SDR，选一个新的 `.mp4` 目的地。用 **Review export frames** 预检边界画面，再点 **Export MP4**。导出完成后可播放文件核对音画。交付选项见 [第 07 章](07-delivery.md)。

![桌面工作区中的素材库、成片监视器、检查器与多轨时间线](../images/readme/desktop-edit.webp)

## 桌面与横版工作区

顶栏提供 **Edit**、**Nodes**、工程名称、文件操作、撤销和重做。左侧是素材或节点库，中央上半区是监视器，右侧是检查器。底部时间线跨整个工作区，可拖动分隔线增加轨道空间。左库、右检查器都有面板开关。切入 **Nodes** 后，图画布和片段条用于编辑当前片段，监视器仍显示序列中的图像。

横屏手机和宽屏平板使用同一类布局。横版入口从约 580 逻辑像素开始，约 1120 逻辑像素可同时停靠左右栏。较窄的横版可切换所需侧栏。桌面窗口支持从顶栏拖动和从边缘调整尺寸。默认 macOS 窗口按钮在左侧，Windows 在右侧。

![Android 模拟器的横屏多轨工作区](../images/readme/android-edit.webp)

## 手机竖屏工作区

竖屏从顶部工程与序列入口开始，依次是监视器、监看与播放控制、时间线、片段操作和底部导航。默认打开 **Edit**。切换 **Media** 浏览素材和源画面，切换 **Nodes** 编辑已选中的视频或图片片段。返回 **Edit** 继续操作原时间线。

| 入口 | 常用操作 |
| --- | --- |
| 顶栏 **Project menu** | 新建、打开、重命名、保存、另存为、自动保存、上一版本恢复及 **Session status** |
| 顶栏序列名称 | 画幅和帧率、切换或新建序列、色彩、嵌套和交换 |
| **Media** | 导入、搜索、源预览和入出点。素材操作面板集中重连、代理、输入解释和转录 |
| **Edit · 片段** | **Split**、**Properties**、**Delete clip**。**Delete options** 提供波纹删除，**Add** 通往素材、标题、字幕和 SRT 导入 |
| **Edit · 时间线** | 标尺旁可适合序列、开关吸附、加标记、多选、切换精剪模式和打开关键帧。**Timeline view** 调整缩放、概览和时间线优先。左侧轨头栏的 **Add video track** 增加视频轨 |
| **成片监视器** | Edit 和 Nodes 都可打开 **Color scopes**、安全区和总输出混音。同步了两个以上机位且在成片监看时显示 **Camera angles** |
| **Nodes** | 图画布、片段切换条、添加效果、参数、监看和节点操作 |
| **Export** | 成片、母版、字幕、音频、文件副本和队列入口，具体菜单随当前工作区和工程内容显示 |

点选片段后打开 **Properties**。时间、画面、遮罩、关键帧、文字或音频选项随对象变化。较长表单可用 **Expand** 展开。参数输入以界面上的 **Apply…**、勾号或提交键生效。横竖屏切换保留工程上下文，转屏时正在拖动的手势会取消。

横版序列在竖屏优先按可用宽度适配。竖版序列会获得更多监看空间，画面区上限约为安全区可用高度的 50%，窄屏会继续给时间线留空间。需要更多轨道时，使用 **Timeline view → Toggle timeline priority**，将上限切到约 35%。

![手机竖屏编辑横版序列](../images/readme/mobile-edit.webp)

![手机竖屏编辑竖版序列](../images/readme/mobile-portrait.webp)

## 监视、逐帧与全屏

- **成片监视器**看活动序列的轨道合成。标尺点击、传输按钮和时间码定位使用序列帧。触屏可点时间码进入精确帧定位。带声序列的播放由音频输出驱动画面进度。
- **源监视器**看当前素材，可按来源定位和做入出点，详见[素材章节](02-media.md#源监视器和入出点)。它与序列播放头是不同的上下文。
- **全屏审看**从监视器旁进入。横版序列在系统允许时用横屏全屏，竖版序列用适合的方向。方向锁定时按当前方向适配。点画面显隐控制，拖进度、逐帧或播放。退出时保留主动定位的新播放头，并返回原工作区。
- **Session status** 在竖屏的 Project menu 和横屏底部状态栏。导入、播放或交付遇到问题时，记下这里的状态与对应素材和帧位置。
- 点成片监视器旁的 **Show safe areas** 显示两条参考框。动作安全区距画布每边 5%，标题安全区每边 10%。辅助线只用于审看。
- **示波器**从成片监视器打开。参考图和原始对比在 Nodes 的监看工具。它们用于检查画面，具体入口和读数见[节点与调色](05-color.md#监看对比与镜头匹配)。

![横屏全屏审看](../images/readme/mobile-landscape.webp)
