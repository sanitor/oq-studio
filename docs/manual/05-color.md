# 05 节点、调色与 HDR

[返回目录](README.md)

![调色节点与参考画面](../images/readme/grade.webp)

## 建立和编辑节点图

1. 在时间线选中片段，打开 **Nodes**。在图上方的片段条可直接换镜头，调色图属于当前片段和它的活动版本。分割会克隆各自的配置。
2. 节点图从只读 **Clip Source** 到只读 **Output**。全景片段另有受保护的 **360 Stitch**。在分类效果中搜索名称并添加。串行效果插到选中节点之后或可用的默认位置。多输入项目要连接每个实际使用的端口。
3. 拖节点标题摆放节点，拖空白平移，缩放或用适合画布工具找回全图。用 Shift 或触屏多选，菜单有全选、复制、粘贴和移除。图上的位置与连线随工程保存。
4. 拖输出端口到兼容输入端口，触屏也可依次点选两端，或打开链接浏览器选择节点和端口。可选中边重连、删边或取消操作。避免环路、同一输入多条连接和缺失的输出路径。
5. 选节点进入属性，修改标签、支持的输出尺寸和参数。数值可确认输入，部分滑块和轮控在拖动时提供草稿预览，松手合成一条历史。可用 **Apply** 提交或 **Discard** 舍弃正在编辑的草稿。
6. 图形和代码改动在 GPU 上验证后才进入工程。报着色器语法或端口错误时，上一张有效画面和已保存配置保留，继续修草稿或丢弃。**Bypass node** 旁路适用的图像节点，保留连线和参数，**Enable node** 恢复。可临时监看某个中间输出，交付仍走已保存的 Output。

用效果目录中的预览入口先看候选效果，满意后点 **Apply previewed effect** 提交，再选节点调整参数。内置效果名称、参数及自定义配置见第八章。[节点效果与参数索引](08-nodes-reference.md)

## Color Corrector

添加 **Color Corrector** 后，在 Inspector 选择阶段。每个阶段可单独旁路或重置。调色时先解释素材的输入色彩，再设置整体基调，最后做局部限色。下表以应用显示单位为准。

| 阶段 | 控件与操作 |
| --- | --- |
| Primaries 白平衡 | **Temperature** 蓝到黄、**Tint** 绿到品红。两者是相对量，范围 −100 到 100，0 为中性。**Exposure** 按档数输入，−16 至 +16 EV，滑动范围集中在 −4 至 +4 EV |
| Primaries 影调 | Lift R/G/B（−2 至 2，默认 0）侧重低端，Gamma R/G/B（0.1–4，默认 1）调整中间调，Gain R/G/B（0–8，默认 1）乘各通道，Offset R/G/B（−4 至 4，默认 0）整体加减；**Contrast** 0.1–4，默认 1，**Contrast pivot** 0.001–4，默认 0.18 |
| Primaries 色彩 | **Saturation** 0–400%，100% 为原饱和度；**Color boost** 0–2，默认 0，调整较弱的色彩 |
| HDR Zones | Black、Shadows、Dark、Light、Highlights、Specular 六个重叠区。每区曝光 −16 至 +16 EV，默认 0，饱和度 0–400%，默认 100%。Shadow / Highlight center 以档数设区间中心（−12 至 +12，默认 −2 和 +2）。Outer zone range 和 Zone falloff 为 0.1–8 stops，默认 2，控制外部区间与过渡 |
| Curves | Master 以及 R/G/B 分别在 −4、−2、0、+3 EV 四个亮度锚点调整，幅度 −4 至 +4 EV。默认各锚 0 EV。先用 Master 改整体影调，再用单通道校正偏色 |
| RGB Mixer | 每个输出通道可混入三个输入通道。九项系数各 −4 至 +4，默认矩阵对角 1、其余 0。可做通道置换或定量混色 |
| Qualifier | 勾选 **Qualifier enabled** 后，用 **Hue center**（0–360°）、**Hue half-width**（0–180°）、饱和度和亮度的上下限（0–1）选取作用范围。**Qualifier softness** 0.001–0.5，默认 0.04。**Output → Matte** 检查白色选择区、黑色保护区和灰色过渡，交付彩色结果前切回 **Image** |

对照媒介中性物体调白平衡，使用示波器观察整体饱和度和亮度，再用前后分屏辨认变化。HDR Zones 的调色可以用于普通 SDR 输出，交付格式由导出预设决定。

### 导入 3D LUT

选片段后从 Nodes 的工具中点 **Import CUBE LUT**，选取 .cube 文件。支持三维网格边长 2–33，可读取 DOMAIN_MIN / DOMAIN_MAX。文件必须给齐对应行数的 RGB 样本。导入后数据嵌入工程，原 .cube 文件移走仍可重开。确保 LUT 与其输入色彩约定匹配，按所需顺序接在 Corrector 前或后，监看中间节点可检查 LUT 单独造成的变化。

## 监看对比与镜头匹配

- Edit 和 Nodes 的成片监视器都可打开示波器。窄监视器点 **Color scopes**，宽鼠标布局用 **Color scope** 下拉框。打开后可在波形窗通过 **Change color scope** 切换类型，点 **Close scopes** 关闭。支持 RGB histogram、Luma waveform、RGB parade 和 Vectorscope。Histogram 用红、绿、蓝显示各通道的分布，Waveform 按画面水平位置看亮度，RGB Parade 把三通道分栏显示。Vectorscope 的轨迹按色相染色，六个色靶可用于参照。Waveform、RGB Parade 和 Vectorscope 中，同一区域命中的采样越多，轨迹越亮。读数来自带效果和合成的 SDR 程序画面，使用 8 位显示码值。
- 选中一个源或中间节点，点 **View selected node**。再点 **View final output** 返回完整节目。**Compare original**会对同一帧做分屏，拖 **Original comparison split** 改分界，点 **Close comparison** 退出。检查交付效果时返回 Final，并关闭临时比较。
- 暂停后点 **Grab still** 从当前画面抓参考帧。工程可保存最多八张，选 **Reference still** 切换，**Show still / Show live** 在参考与实时画面间切换。删除参考帧可撤销。
- 一次匹配从单个在线、可编辑、可见的 SDR 镜头开始。选参考图，停在待调整镜头上后点 **Match shot**，根据中间调的亮度和 RGB 比例添加可编辑的 Corrector，再按需要调整结果。叠加多轨或 HDR 镜头时，先选适用的画面和工作流。
- **Grade versions** 中复制当前方案，输入名字后切换比较。每个版本保存独立的节点图和对应动画，活动版本决定监看和交付。可重命名和删除多余版本。用 **Copy grade / Paste grade** 跨镜头复用活动图及支持的参数动画，选好目标版本再粘贴，目标剪辑位置、速度和空间变换会保留。

## 轨道与序列调色

在 **Sequence** 中分别调整所选视频轨的曝光与饱和度，以及整个时间线的曝光与饱和度。轨道调色可统一同一机位的多个镜头。片段的节点效果先求值，各轨调整之后合成，时间线设置最后应用。设置随当前序列保存，可撤销，预览与导出共用。

## 色彩管理与 HDR

1. 在 **Media → Input color** 选 Auto 或指定 Sony **S-Log3 / S-Gamut3.Cine**、**S-Log3 / S-Gamut3**、**S-Log2 / S-Gamut**。按拍摄设置选择。显式选择优先，然后读取解码帧的标签，容器标签补齐缺失信息。色彩解释与素材存储位深分别决定。
2. 在 **Sequence** 开启 **Managed color · ACEScg**。线性时间线以 AP1/D60 为工作色域，HDR 漫反射参考白为 203 cd/m²。启用选项前，旧 SDR 序列维持原来的观看行为。选择代理预览时输入解释仍来自原素材配置。
3. 编辑监视器和示波器继续使用 SDR 显示变换。需要原生 HDR 监看时启用 **Toggle HDR monitor**。桌面独立监看窗口的状态会随显示器和系统 HDR 改变，可显示 **native HDR** 或 **SDR fallback**。移动端显示取决于设备和图形表面，看到不可用或 fallback 时按 SDR 编辑预览判断。
4. 导出可选 SDR Rec.709、HDR10 PQ 和 HLG。HDR10 使用 BT.2020/D65、1,000 cd/m² 峰值和 0.005 cd/m² 最低亮度母版声明，该预设省略 MaxCLL 与 MaxFALL。HLG 使用 BT.2020，参考显示为 1,000 cd/m² 与 gamma 1.2。PQ 与 HLG 均需要 HEVC Main10 硬件编码能力。
5. HDR 路径支持内置 Color Corrector 和兼容的合成、LUT；自定义旧式着色器、嵌套序列等会被预检阻止。按错误找到导出范围内受影响的可见片段，移除不兼容处理或选择适合的 SDR 输出。HDR 用的元数据由交付预设决定，打开 HDR 监视器不会改变交付预设。

[上一章 标题、字幕、合成与动画](04-composite.md) · [下一章 全景与本地 AI](06-special.md) · [HDR 数值参考](../../apps/open_quartz_video_editor/HDR_WORKFLOW.md)
