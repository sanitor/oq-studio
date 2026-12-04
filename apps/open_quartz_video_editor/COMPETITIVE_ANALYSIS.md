# OpenQuartz Studio 桌面竞品功能对照与 Roadmap 建议

**对照日期 2026-12-04 · Studio 基线 `5fb57316`**

Studio 桌面版已有 H.264/HEVC 硬解、多轨时间线、可编程节点调色、本地语音粗剪和基本专业交付。当前最影响桌面工作流的是**常用专业素材进不来、长项目整理与精剪步骤多、交给下游时丢失编辑信息或有效位深**。建议先用三个桌面项目验收后续投入。

| 参考产品 | 对标任务 | Studio 当前最明显的差距 |
| --- | --- | --- |
| 剪映专业版 | 完成一条有字幕、配乐和动效的中文口播片 | 字幕样式与批量编辑、成套文字版式、录配音、定格／倒放／变速、常见转场 |
| DaVinci Resolve | 将时间线交给调色和混音，按规格交付母版 | 专业源格式、可靠时间线交换、母版有效位深、分组调色、混音总线 |
| Adobe Premiere | 组织双机位采访素材，从代理和文本粗剪进入键盘精剪 | 素材箱与元数据、代理挂接、波形／时间码同步、键盘精剪、工程打包 |

## 对照范围

- **Studio**按当前仓库核对 Windows 和 macOS 的功能入口。 [Studio 实现说明](README.md)
- **剪映**以中国大陆剪映专业版为参考。模板、云空间和部分 AI 功能会随版本、会员与账号变化。 [剪映官网](https://www.capcut.cn/) · [剪映专业版](https://apps.apple.com/cn/app/%E5%89%AA%E6%98%A0%E4%B8%93%E4%B8%9A%E7%89%88/id1529999940?platform=mac)
- **Resolve**以 21 系列桌面版为参考，标注已确认的 Studio 付费项。编解码、监看和部分 AI 能力受操作系统、硬件及版本影响。 [Resolve 21 新功能](https://www.blackmagicdesign.com/products/davinciresolve/whatsnew) · [Studio 功能](https://www.blackmagicdesign.com/products/davinciresolve/studio)
- **Premiere**以桌面 27.0 为参考。After Effects、Audition、Media Encoder 和 Frame.io 参与的工作流在对应条目标明。 [桌面 27.0 发布说明](https://helpx.adobe.com/premiere/desktop/whats-new/release-notes.html) · [Adobe 桌面帮助](https://helpx.adobe.com/premiere/desktop.html)

62 项功能中，Studio 有 17 项已具备、31 项部分覆盖、14 项缺失。**已**表示存在可用入口，**部分**表示已有实现且覆盖有限，**缺**表示缺少该项可用工作流。竞品列的 **—** 表示本轮官方资料未确认。竞品操作耗时、画质和性能待同素材实测。

## 功能对照

### 素材与工程

| 能力 | Studio | 剪映专业版 | Resolve | Premiere |
| --- | --- | --- | --- | --- |
| 基本影音和静图导入 | **已** H.264/HEVC、AAC/PCM、PNG/JPEG，有可定位的时间戳要求 | 面向常见视频、图片和音频 | 多类视频、音频、静图与图像序列 | 多类视频、音频、静图与图像序列 |
| 专业源格式 | **缺** ProRes 源、DNxHR/MXF、相机 RAW 等 | — | ProRes、DNxHR、BRAW 等，平台与封装有别 | ProRes、DNxHR、MXF、部分相机 RAW |
| 桌面批量导入 | **已** 文件多选、批量路径、汇总重复或失败项 | 工程素材批量导入 | 文件夹、媒体池和媒体管理 | 导入视图、项目面板和摄取设置 |
| 素材箱、标签、元数据筛选 | **部分** 平铺素材库、名称搜索。缺素材箱、标签和镜次筛选 | 工程素材面板 | Bins、Smart Bins、相机与场记元数据 | Bins、搜索素材箱、可配置元数据 |
| 源时间码和卷名 | **部分** UI 有源 PTS 和帧定位。缺场记时间码和卷名工作流 | — | 源时间码、Reel、相机/场记字段 | 源时间码、Tape、相机/音频元数据 |
| 代理和回原片 | **部分** 可批量生成内置低分辨率代理，导出回原片。缺外部代理挂接和自选规格 | — | Proxy Generator、链接与切换 | 摄取时生成、挂接外部代理、切换 |
| 离线素材重连 | **已** 按内容指纹扫目录及子目录 | — | 按位置重连、替换和修改源文件夹 | Link Media、自动重连选项 |
| 自动保存与版本 | **部分** 恢复快照和上一个保存版本 | 草稿自动保存 | Live Save、工程备份 | 自动保存、版本化备份 |
| 工程归档与随项目收集素材 | **缺** 工程文件可另存。没有一键收集素材并打包 | 云空间支持范围随版本和会员 | Project Archive、Media Management | Project Manager 收集或转码归档 |

依据 [Studio 素材与时间线](README.md#timeline-editing) · [Studio 媒体入口](src/media.rs) · [剪映专业版](https://apps.apple.com/cn/app/%E5%89%AA%E6%98%A0%E4%B8%93%E4%B8%9A%E7%89%88/id1529999940?platform=mac) · [Resolve Media](https://www.blackmagicdesign.com/products/davinciresolve/media) · [Resolve 21.1 编解码表](https://documents.blackmagicdesign.com/SupportNotes/DaVinci_Resolve_21_Supported_Codec_List.pdf?_v=1790578810000) · [Adobe 桌面帮助](https://helpx.adobe.com/premiere/desktop.html) · [Adobe 工程归档](https://helpx.adobe.com/premiere/desktop/organize-media/transfer-files/copy-transcode-or-archive-project.html)

### 时间线与多机位

| 能力 | Studio | 剪映专业版 | Resolve | Premiere |
| --- | --- | --- | --- | --- |
| 多轨、轨头、轨道混合 | **已** 多视频和音轨、锁定、重排、轨道混合模式 | 多轨编辑 | Cut/Edit 多轨、复合片段与轨道控制 | 多轨、轨目标与同步锁 |
| 精确剪辑、选择与吸附 | **已** 分割、修剪、移动、多选、吸附、标记、撤销 | 拆分、对齐、片段操作 | 帧级剪辑、标记、吸附 | 帧级剪辑、标记、吸附 |
| 波纹、滚动、滑移、滑动 | **已** 波纹删除与同步轨、数值滚动切点、Slip/Slide | 主轨磁吸和联动剪辑 | Edit 完整精剪工具 | 桌面完整精剪工具 |
| 源监视器、覆盖和四点编辑 | **部分** 源 In/Out、Insert/Overwrite、音视频目标。缺完整四点 | — | 源/成片监视器、三点和四点 | 源/成片监视器、三点和四点 |
| 键盘精剪 | **部分** 有快捷操作，缺成套可配置的精剪键位和映射 | 多种快捷操作 | J/K/L、键位映射、专用剪辑键盘 | J/K/L、可自定义快捷键 |
| 多序列、嵌套、复用 | **已** 多序列、复制、实时嵌套并继承子序列混音 | 多时间线 | 多时间线、Compound Clip、嵌套 | 多序列、嵌套、子序列 |
| 手动多机位切换 | **部分** 一组最多四个素材，播放头切换或替换，保留原声音 | 多机位监视与切换 | 多机位，音视频可分别切换 | 多机位源序列，可分别处理声音 |
| 多机位自动同步与分段 | **缺** 逐个手工设置同步点 | 支持波形一键对齐 | 波形、时间码、标记及机位组织 | 音频、时间码、标记和相机标签 |
| 变速、倒放、定格 | **部分** 正向恒速 25%–400%，声音随速度变调。缺倒放、定格和速度曲线 | 变速曲线、倒放、定格 | Retime、速度曲线、定格、倒放 | Time Remapping、倒放、定格 |
| 保音高、插帧 | **缺** 变速保音高和光流补帧 | — | 保音高与光流。Speed Warp 等依版本 | 音高控制、光流及时间插值 |
| 转场与调整片段 | **部分** 相邻叠化。缺常用转场库与调整片段 | 转场库与常用预设 | 转场、Adjustment Clip | 转场、Adjustment Layer |

依据 [Studio 时间线](README.md#timeline-editing) · [Studio 多机位](README.md#多机位剪辑) · [剪映官网专业版功能](https://www.capcut.cn/) · [剪映专业版开发者说明](https://apps.apple.com/cn/app/%E5%89%AA%E6%98%A0%E4%B8%93%E4%B8%9A%E7%89%88/id1529999940?platform=mac) · [Resolve Edit](https://www.blackmagicdesign.com/products/davinciresolve/edit) · [Adobe 多机位](https://helpx.adobe.com/be_en/premiere/desktop/edit-projects/set-up-multi-camera-sequences-for-editing/create-a-multi-camera-source-sequence.html) · [Adobe 变速](https://helpx.adobe.com/premiere/desktop/edit-projects/change-clip-speed/change-clip-speed-using-the-speedduration-option.html)

### 字幕、图文与动画

| 能力 | Studio | 剪映专业版 | Resolve | Premiere |
| --- | --- | --- | --- | --- |
| 字幕轨、SRT 与烧录 | **已** 独立轨、UTF-8 SRT 导入和导出、烧录 MP4 | 有字幕编辑，字幕文件交换的适用范围本轮未确认 | 独立轨、字幕交换和烧录 | 字幕轨、旁车字幕、烧录和可用格式内嵌 |
| 字幕样式、安全区与弹字 | **部分** 白字深底固定样式。缺样式批量修改、安全区和逐字动画 | 字幕样式、花字、歌词和动效 | 字幕轨与逐条样式、模板 | 字幕样式、图层转换及文字动画 |
| 多语言交付 | **部分** 可生成并导出单条字幕轨。缺翻译和多语言轨管理 | 识别和字幕工具，具体语种随版本 | 多字幕轨，可选轨道进行交付 | 多字幕轨、翻译字幕 |
| 标题、字体和版式 | **部分** 基础标题、字号、空间变换。缺字体管理、丰富排版与文字预设 | 字体、花字与标题模板 | Text+、Fusion 标题、文本样式 | 文本样式、图形和 MOGRT |
| 画中画、变换、裁切和透明度 | **已** 多轨叠加、变换手柄、裁切与透明度 | 画中画、裁剪、混合 | 多层合成、Inspector 变换 | 多视频轨、Motion 和裁切 |
| 关键帧和曲线 | **已** 空间、透明度、裁切和节点浮点参数，含 Bezier 和批量操作 | 常用属性关键帧和曲线 | Spline、曲线与关键帧，适用 Edit/Fusion | 效果关键帧、缓动和图形编辑 |
| 横竖版改编与主体重构图 | **部分** 可建不同画幅序列并手工构图。缺主体自动保持构图 | 支持常见画幅，自动构图范围本轮未确认 | Smart Reframe（Studio） | Auto Reframe、可复制为不同画幅 |
| 可复用包装与素材库 | **缺** 缺用户包装模板、内置贴纸、字体及音乐库 | 剪同款、贴纸、素材和商用服务 | 内置标题、效果及 Fusion 模板 | MOGRT 和 Adobe Stock，授权由来源决定 |

依据 [Studio 字幕、标题与关键帧](README.md#timeline-editing) · [剪映官网](https://www.capcut.cn/) · [剪映专业版](https://apps.apple.com/cn/app/%E5%89%AA%E6%98%A0%E4%B8%93%E4%B8%9A%E7%89%88/id1529999940?platform=mac) · [Resolve 新功能](https://www.blackmagicdesign.com/products/davinciresolve/whatsnew) · [Resolve Studio](https://www.blackmagicdesign.com/products/davinciresolve/studio) · [Adobe 字幕翻译](https://helpx.adobe.com/ca/premiere/desktop/add-text-images/insert-captions/translate-captions.html) · [Adobe 桌面帮助](https://helpx.adobe.com/premiere/desktop.html)

### 合成与调色

| 能力 | Studio | 剪映专业版 | Resolve | Premiere |
| --- | --- | --- | --- | --- |
| 片段节点、串并联与预览 | **已** 可接片段图分支，混合、亮度遮罩、旁路、看中间输出 | 效果、调节和蒙版叠加 | Color 节点与 Fusion 合成图 | Premiere 有效果栈。复杂合成可联动 After Effects |
| 自定义 Shader、第三方效果 | **部分** 自定义 WGSL 节点编辑和编译。缺通用插件宿主 | 内置效果与预设 | Fusion 扩展和 OFX 生态 | 视频效果插件，亦可联动 After Effects |
| 基础调色和二级选区 | **已** Primaries、曲线、RGB Mixer、HDR 分区与 HSL Qualifier | 色轮、HSL 与曲线 | 常规、Log、HDR 色轮及多种 Qualifier | Color Mode、Lumetri、HSL Mask |
| 色彩管理与相机 Log | **部分** 浮点 ACEScg、有限 Sony Log 预设和 Auto。缺更多相机映射与可选输出变换 | — | RCM、ACES、多相机输入色域与输出变换 | 序列色彩管理、源色彩覆盖及输出色域 |
| LUT 导入与管理 | **部分** 线性 ACEScg CUBE，2–33 点。缺工作域选择和 LUT 库管理 | — | 多种 LUT 分配方式和管理 | Lumetri 输入及 Look LUT |
| 示波器和 HDR 监看 | **部分** RGB Parade、矢量、波形、直方图基于 SDR 显示。独立原生 HDR 监看受平台与设备限制 | — | HDR 示波与专业监看路径 | Lumetri Scopes、HDR 输出和监看 |
| 调色版本、静帧与镜头匹配 | **部分** 版本、拷贝、静帧、原图对照。自动匹配限定单片段 SDR 曝光 | — | Gallery、版本、照片对照与镜头匹配 | 对比视图、Color Match |
| 分组与共享调色 | **部分** 轨道/序列曝光饱和度。缺镜头组前/后级与共享节点 | 调节层可覆盖范围 | Groups、前/后级、共享节点和时间线级调色 | Adjustment Layer、共享源片段效果 |
| 形状遮罩和跟踪 | **部分** 矩形、椭圆、多边形、羽化，有限时长的平移、缩放、旋转和手动纠偏 | 钢笔和常用形状蒙版 | Power Windows、跟踪、Fusion 的平面与 3D 相机跟踪 | 形状遮罩、跟踪及 Object Mask |
| 抠像、稳定和复杂合成 | **部分** 本地人像遮罩与亮度遮罩。缺成套色键、稳定、任意对象精修及 3D | 智能抠像 | Fusion 色键、Roto、3D、稳定。Magic Mask 属 Studio | Ultra Key、Warp Stabilizer、Object Mask。复杂合成联动 After Effects |
| 高级画面修复 | **缺** 暂无成套时间/空间视频降噪和修复工作流 | — | Studio 时间/空间降噪及画面修复工具 | 画面处理效果与第三方扩展 |

依据 [Studio 节点工作区](README.md#nodes-workspace--phase-7) · [Studio 遮罩与匹配](README.md#遮罩纠偏与镜头匹配) · [Studio HDR](HDR_WORKFLOW.md) · [剪映官网](https://www.capcut.cn/) · [Resolve Color](https://www.blackmagicdesign.com/products/davinciresolve/color) · [Resolve Fusion](https://www.blackmagicdesign.com/products/davinciresolve/fusion) · [Adobe 27.0 发布说明](https://helpx.adobe.com/premiere/desktop/whats-new/release-notes.html) · [Adobe 防抖](https://helpx.adobe.com/uk/premiere/desktop/add-video-effects/commonly-used-effects/warp-stabilizer-settings.html) · [Adobe Dynamic Link](https://helpx.adobe.com/premiere/desktop/use-premiere-with-other-apps/working-with-other-adobe-applications/share-assets-between-after-effects-and-premiere-using-dynamic-link.html)

### 音频

| 能力 | Studio | 剪映专业版 | Resolve | Premiere |
| --- | --- | --- | --- | --- |
| 波形、音画链接和采样级编辑 | **已** 波形、链接/解除链接、独立修剪和采样输入 | 波形、分离音频、基础编辑 | Fairlight 采样级编辑及同步 | 波形、音频时间单位、链接及独立编辑 |
| 片段音量、淡化和交叉淡化 | **已** 片段增益、淡入淡出、原速交叉淡化 | 音量和淡入淡出 | 多种淡化曲线、交叉淡化 | Clip Mixer、音频转场、淡化 |
| 轨道混音器与声像 | **部分** 增益、静音、独听、峰值及削波。缺声像和完整主控 | 立体声平衡和基本混音功能 | 声像、表头、混音台 | Track Mixer、声像和表头 |
| 录配音、现场录制与 ADR | **缺** 需另录再导入 | 配音、文本朗读 | 轨道录音、监听、ADR | 轨道录音和时间线录配音。高级处理可联动 Audition |
| 对白修复、降噪与 EQ | **缺** 缺标准 EQ、压缩、限幅、对白增强和降噪控件 | 分离人声、降噪 | 通道 EQ、动态、对话工具，部分需 Studio | Enhance Speech、内置音频效果 |
| 自动压低背景音乐和踩点 | **缺** 手工编辑音频，缺 Ducking 和节拍工具 | 音乐节拍与卡点 | 音频处理与自动化 | Essential Sound 自动 Ducking |
| 音频总线、自动化和插件 | **缺** 立体声混音与分轨。缺可路由总线、轨道自动化、VST、沉浸声 | — | FlexBus、插件、自动化、沉浸声，部分依版本 | Submix、轨道自动化、音频插件 |
| 响度、真峰值和分轨交付 | **已** 48 kHz/24-bit 立体声 WAV、对齐分轨、LUFS/dBTP 归一化与报告 | — | 广播响度、总线及分轨交付 | 响度计量、多声道输出和音频交换 |

依据 [Studio 音频交付](README.md#音频交付) · [Studio 混音](README.md#实际渲染与边界) · [剪映官网](https://www.capcut.cn/) · [剪映专业版](https://apps.apple.com/cn/app/%E5%89%AA%E6%98%A0%E4%B8%93%E4%B8%9A%E7%89%88/id1529999940?platform=mac) · [Resolve Fairlight](https://www.blackmagicdesign.com/products/davinciresolve/fairlight) · [Adobe Track Mixer](https://helpx.adobe.com/premiere/desktop/add-audio-effects/advanced-audio-techniques/about-audio-track-mixer.html) · [Adobe Ducking](https://helpx.adobe.com/premiere/desktop/add-audio-effects/adjust-volume-and-levels/automatically-duck-audio.html)

### 转录、搜索与 AI

| 能力 | Studio | 剪映专业版 | Resolve | Premiere |
| --- | --- | --- | --- | --- |
| 从讲话生成字幕 | **已** 本地 Whisper。需准备模型并配置 CLI | 智能字幕和歌词识别 | 音频转录和自动字幕，适用功能依版本 | Speech to Text、从转录生成字幕 |
| 按文本粗剪 | **部分** 搜索原素材、选择句子生成新序列。缺现有时间线双向同步和直接删词剪辑 | 智能剪口播，文本与时间线联动范围本轮未确认 | 文本式编辑和剪辑，适用功能依版本 | 源和序列转录，按文本添加或删除片段 |
| 转录资产持久化、大批量和说话人 | **部分** 生成的片段和字幕随工程保存，转录本身随会话结束。缺批量索引与说话人工作流 | — | 素材转录、说话人等工具，适用功能依版本 | 转录管理、批量转录及说话人 |
| 按画面、对话、元数据搜素材 | **部分** 仅素材名称和当前转录搜索 | — | Studio IntelliSearch，需模型和预分析 | Media Intelligence，本地分析。视觉搜索的语言限制见官方 |
| 本地智能抠像或对象遮罩 | **部分** 本地人像分割，需准备模型。缺交互选物与完整修边 | 智能抠像 | Studio Magic Mask | Object Mask，支持跟踪，硬件加速受设备约束 |
| 文本朗读、生成音效、画面生成 | **缺** 暂无这些创作入口 | 文本朗读和生成工具，视版本/权益 | 工具以剪辑、搜索和修复等为主。生成素材能力本轮未逐项确认 | Firefly 生成式延伸、图像、音效、更多生成工具。适用版本和权益有别 |

依据 [Studio 本地转录](README.md#本地转录与文本粗剪) · [剪映官网](https://www.capcut.cn/) · [Resolve 21 新功能](https://www.blackmagicdesign.com/products/davinciresolve/whatsnew) · [Adobe 文本编辑](https://helpx.adobe.com/ph_fil/premiere/desktop/edit-projects/edit-video-using-text-based-editing/overview-of-text-based-editing.html) · [Adobe 本地媒体搜索](https://helpx.adobe.com/premiere/desktop/organize-media/file-organization/search-for-media-using-ai-powered-media-intelligence.html) · [Adobe 27.0 发布说明](https://helpx.adobe.com/premiere/desktop/whats-new/release-notes.html)

### 导出、交换与协作

| 能力 | Studio | 剪映专业版 | Resolve | Premiere |
| --- | --- | --- | --- | --- |
| SDR 常用视频交付 | **已** H.264 MP4/AAC、帧范围、尺寸、帧率与码率预设 | 面向分享的分辨率、帧率、码率选项，官方列出 4K | Deliver、Quick Export、按交付场景配置 | 可配置编码、代理与多类发布预设 |
| HDR10 / HLG 交付 | **部分** HEVC Main10、PQ 或 HLG。存在素材、编码器和设备限制 | — | HDR 交付。Dolby Vision、HDR10+ 等看 Studio/许可 | 色彩管理和 HDR 导出，具体格式见 Adobe |
| 高精度专业母版 | **部分** 有 SDR ProRes 422 HQ 和 24-bit PCM，母版输入来自 8-bit SDR 渲染 | — | 高位深专业编码、图像序列和母版 | ProRes、DNxHR、DPX 等，依格式与平台 |
| 带透明通道、图像序列和标准发行包 | **缺** ProRes 4444 透明通道、EXR/DPX、IMF/DCP 等 | — | 支持多类图像序列和专业交付，IMF/DCP 见编码表与许可 | 透明通道、图像序列及专业交付，依格式与编码 |
| 导出队列与任务恢复 | **部分** MP4 快照、串行队列、取消和重试。重启后中断任务从头开始 | — | Deliver Render Queue，多任务和多规格 | Adobe Media Encoder 排队、多格式和后台桌面编码 |
| 剪辑时间线交换 | **部分** OTIO 常速轨道、切点、间隙、标记。转场、标题、嵌套等省略或受限 | — | XML、AAF、EDL 等，按格式和范围转换 | XML、AAF、EDL 等，按格式和范围转换 |
| 混音交接 | **部分** 对齐 WAV 分轨加响度报告。缺可编辑 AAF 交接 | — | AAF、分轨与总线交付 | AAF、可移交 Audition 等工具 |
| 团队共享和冲突管理 | **缺** 本地工程，无团队工程库和多人编辑 | 云空间。多人同改行为本轮未确认 | Blackmagic Cloud 工程库与多人协作 | Team Projects、Productions 共享工程 |
| 审阅链接、逐帧评论和版本 | **缺** 先导出文件再另行发给审阅者 | — | Blackmagic Cloud 审阅与 Presentations 工作流 | Frame.io 审阅、帧级评论和版本 |

依据 [Studio 交换与母版](README.md#时间线交换与专业母版) · [Studio HDR](HDR_WORKFLOW.md) · [剪映专业版](https://apps.apple.com/cn/app/%E5%89%AA%E6%98%A0%E4%B8%93%E4%B8%9A%E7%89%88/id1529999940?platform=mac) · [剪映云空间](https://www.capcut.cn/my-cloud) · [Resolve 21.1 手册](https://documents.blackmagicdesign.com/UserManuals/DaVinci_Resolve_21.1_Reference_Manual.pdf?_v=1788850812000) · [Resolve 编解码表](https://documents.blackmagicdesign.com/SupportNotes/DaVinci_Resolve_21_Supported_Codec_List.pdf?_v=1790578810000) · [Resolve 协作](https://www.blackmagicdesign.com/products/davinciresolve/collaboration) · [Adobe 导出格式](https://helpx.adobe.com/uk/premiere/desktop/render-and-export/export-files/supported-export-file-formats.html) · [Adobe 导出选项](https://helpx.adobe.com/premiere/desktop/render-and-export/export-files/export-options-in-premiere.html) · [Adobe 桌面帮助](https://helpx.adobe.com/premiere/desktop.html) · [Adobe Frame.io 帧级评论](https://helpx.adobe.com/in/premiere/desktop/collaborate-with-others/share-for-review-using-frame-io/add-comments-on-shared-projects.html)

## 建议 Roadmap

以下以**Windows 和 macOS 上做短片和访谈、需要时交给现有后期工具**为目标。P0 先解决素材、项目和下游交接的阻断，P1 补日常效率与独立成片能力，P2 深化专业制作。优先级是评审建议。

| 优先级 | 建议补齐 | 最小可验收结果 |
| --- | --- | --- |
| P0 | **ProRes 输入、硬解代理与原片交付**。先支持一组常见的 ProRes 422 系列 MOV，保留源时间码和相机/卷名字段。原片无法硬解时，后台生成可硬解代理供时间线使用。按实际样片安排 DNxHR/MXF 和更多相机格式。 | 两个桌面平台能导入选定的 10-bit 源。用同一条时间线验证代理硬解、多轨播放、逐帧定位、源时间码及回原片交付。在 Log/HDR 样片上核对代理与原片的色彩解释、曝光和高光映射。 |
| P0 | **可交接时间线**。把 OTIO 的导出限制做成可见的预检，确定支持的时间线交换子集。用 Resolve 验证一条可用的切点交接路径，按对方工具需要选择 OTIO 或 XML。 | 交接样片能正确重连，轨序、切点、间隙、原片入出点、标记和声轨有逐项比对结果。省略或需烘焙的项目在导出前列明。 |
| P0 | **可搬运与可恢复工程**。收集工程、素材和渲染所需依赖，保留相对路径和指纹，代理可重建。用真实长工程验证恢复。 | 在 Windows 打包，移走原片后在 macOS 解包并渲染同一选区。检查序列、字体或模型缺件提示、音画链接、节点和关键帧。对大工程记录打开、定位、代理切换和重启恢复的表现。 |
| P1 | **素材组织和多机位**。素材箱、标签、元数据筛选、外部代理挂接。基于源时间码和波形自动对齐，多组及同机位分段可继续切换。 | 30 分钟双机位采访和外录音轨可整理、自动对齐和切换。开头和结尾的音画误差均不超过一帧，保留主声音和手动纠偏入口。 |
| P1 | **键盘精剪、变速与转场**。补齐源/成片间的键盘操作、四点编辑和键位映射。优先定格、倒放、保音高、速度曲线和常见转场。 | 使用键盘完成选段、放置、修剪和切点调整。变速或转场跨保存重开仍保持帧边界，预览和成片一致。 |
| P1 | **文本剪辑、字幕与标题**。持久化素材转录，支持从序列文本定位和删改。在现有 SRT 入口上补批量样式、图文版式、字幕安全区。 | 从一段中文采访剪出成片，从转录定位片段并完成波纹编辑，统一修改字幕样式后输出同步的烧录版和 SRT。 |
| P1 | **配音和对白处理**。补时间线录音、基础 EQ、压缩/限幅、对白清理和音乐 Ducking。 | 在桌面一次完成补录、对白修整、背景音乐处理与响度检查，复开可继续修改。 |
| P2 | **高精度专业母版与监看**。让高位深输入贯穿调色、合成与 ProRes 输出，补 HDR 示波和更多输出规格。 | 用独立解码器验证梯度保留超出 8-bit 的有效精度，检查 PQ/HLG 标签、帧数与声轨。 |
| P2 | **深入调色和混音**。补镜头组、共享节点、更多相机 Log/LUT 域、稳定与平面跟踪。按实际混音需求推进路由、自动化和 AAF。 | 调整跨轨的一组镜头时保留局部修正。对白、音乐、音效可独立送往总线并交付，关键操作可撤销。 |
| P3 | **按需求立项**。多人协作、审阅服务、在线素材生态、生成式创作、完整 3D 合成、沉浸声和发行级交付。 | 以已有项目的下游要求决定范围及集成方式。 |

专业输入与源时间码为可靠的多机位同步和下游重连提供基础。时间线交换和母版精度可独立立项。如果首批桌面用户主要是中文口播团队，优先把字幕、配音和常见变速提到首批验收。如果首批就要交付调色母版，把有效 10-bit 与交换一起列为发布门槛。

### ProRes 代理的色彩验收

- **粗剪代理。** 当前 8-bit H.264 Rec.709 路径用于 SDR 预览。已有实现排除已识别的 Log 和 HDR 素材。 [代理编码](src/proxy.rs) · [代理适用性](src/document.rs)
- **10-bit 代理。** 设备能硬解 HEVC Main10 时，Log/HDR 代理保留源传递函数和色域，避免提前烘焙 SDR 显示映射。原片与代理分别记录实际编码的位深、色域、传递函数、矩阵、范围和色度采样。两路各自转换到同一个 ACEScg 工作空间，再应用同一套片段调色与显示变换。切换代理保留原片帧位置与音画同步。 [Studio 色彩工作流](HDR_WORKFLOW.md) · [Windows Main10 解码配置](https://learn.microsoft.com/en-us/windows/win32/medfound/direct3d-12-video-guids)
- **原片校验。** Main10 的 P010 路径是 4:2:0，ProRes 422 原片是 4:2:2。代理分辨率和压缩也会改变画面细节。正式校色、示波器判读、抠像检查和最终母版均回原片；设备无法硬解原片时，播放走代理，暂停时按需后台解码原片参考帧。 [Microsoft P010 像素格式](https://learn.microsoft.com/en-us/windows/win32/medfound/10-bit-and-16-bit-yuv-video-formats)
- **验收。** 用同一帧的灰阶梯度、肤色和 HDR 高光对照两路画面，记录量化条带、色相偏移或高光裁切。另验收代理硬解、多轨播放、逐帧定位、音画同步及原片交付。HDR 和细部调色以原片参考为准。

### 评审用样片

| 样片 | 比较任务 | 记录项 |
| --- | --- | --- |
| 2 分钟中文口播，带 B-roll 和背景音乐 | 素材箱 → 节奏剪辑 → 识别、修订、统一字幕样式 → 补录与交付，对照剪映专业版 | 完成耗时、操作往返次数、字幕改动数、独立音频和烧录字幕一致性 |
| 30 分钟双机位采访，一条外录音轨 | 摄取与代理 → 自动同步 → 文本粗剪 → 键盘精剪 → 归档复开，对照 Premiere | 重连失败数、首尾音画误差、从原文找到可用片段的时间、归档复开完整性 |
| 混合 SDR / Log / HDR 的调色交付序列 | 代理剪辑 → 回原片 → 跨工具交接、调色和分轨母版，对照 Resolve | 交换省略项、源时间码、帧数、色彩标签、母版有效位深、响度和分轨对齐 |
