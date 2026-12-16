# OpenQuartz Studio 横竖版工作区

## 横版交互复盘

旧布局按平台选界面，横屏平板沿用了手机底栏。桌面虽然已经把素材、监看、节点和检查器并排摆放，但固定侧栏与 280 逻辑像素高的时间线无法随任务调整。长工程反复滚轨道，节点工作区挤小监看；小尺寸轨头、悬浮提示和回车提交也更适合鼠标键盘。横版需要保持桌面工作区的位置关系，并让纯触控用户看得见动作、点得准、改参数时仍能找帧。

当前的布局入口按安全区内的宽高计算。横版宽窗并排显示素材与检查器，较窄的横版一次展开一个侧栏。两侧都可独立收起；横版时间线支持拖动分隔线，双击分隔线恢复高度。触屏设备在横版沿用触控轨头、精确值提交按钮和系统文件流程。竖版使用上方监看、下方时间线以及 Media、Edit、Nodes，按成片监视器、时间线和片段呈现操作。强制紧凑布局选项用于自动化和桌面预览。

两种布局共用 Edit／Nodes 工作区切换、剪辑命令、选区、序列和播放控制。素材与检查器从侧栏变为底部面板时保留编辑对象；时间线、监看和节点画布由同一个窗口维护。已有输入联动测试用于区分一次操作的预览和提交，转屏继续沿用原工程，并取消正在拖动的手柄。按任务验收时分别核对已输入的草稿、源片入出点、节点视口和可见时间线锚点。

后续交互验收按横版空间、竖版快捷路径、两版共同任务的顺序。用连续铺素材、短片段精修、带监看的构图、全景关键帧、方向切换和导出回找测量操作次数。横版参考 DaVinci Resolve iPad 的触控工作区和 Premiere 的上下文检查器。 [DaVinci Resolve for iPad](https://www.blackmagicdesign.com/media/release/20221020-02) · [Premiere Properties](https://helpx.adobe.com/premiere/desktop/add-text-images/stylize-text/about-properties-panel.html)

竖屏多轨工作区覆盖从导入、精剪、节点调色到导出。横版成片可一键进入横屏全屏审看。两种编辑方向共享同一套命令、播放头和选区。

以 iOS 和 Android 手机为设计目标。竖屏和横屏是界面方向，16:9、9:16 和 1:1 是序列画幅。成片监视器始终按序列画幅完整显示。

主要参考 Premiere 手机端的布局。预览在上、播放控制紧贴画面、多轨时间线在下，底部工具随选择变化。OpenQuartz 用固定轨头保留桌面的轨道操作，并在底部提供「素材」「剪辑」「节点」三个工作区入口。 [Adobe Premiere 手机端工作区](https://helpx.adobe.com/premiere/mobile/get-started/workspace-overview.html#editing-workspace)

## 竖屏主界面

<img src="../../docs/images/readme/mobile-edit.webp" alt="16:9 成片贴合屏幕宽度，保留多轨时间线和底部剪辑工具" width="260"> <img src="../../docs/images/readme/mobile-portrait.webp" alt="9:16 成片居中放大，保留多轨时间线和底部剪辑工具" width="260">

顶栏的 OpenQuartz 图标打开工程菜单，序列名打开序列切换和设置，右侧保留撤销、重做与导出。监视器下方可逐帧、播放、输入时间码或进入全屏。预览和时间线共用播放头，时间线的横向平移保留当前位置，点按标尺或拖动播放头才主动寻帧。

时间线里的 V2、V1、A1 等轨头固定在左侧。点视频轨头可选择目标轨并打开轨道操作，点音频轨头可打开该轨的混音控件。点片段进入剪辑上下文。竖版序列的预览占用更多高度，剩余空间留给可滚动的轨道。

### 片段属性与节点工作区

<img src="../../docs/images/readme/mobile-matte.webp" alt="节点工作区保留成片监视器，下方显示片段级节点图和片段切换条" width="260">

点「属性」打开底部面板，可用「展开」增加表单空间。面板显示当前对象和轨道，时间、变换、遮罩、关键帧按组切换。关闭面板回到原片段和时间线视口。

点「节点」打开当前视频片段的节点图。画布占用时间线的位置，底部的片段条切换当前轨道可进入节点编辑的片段。通过「参数」和「监看」访问节点属性、输出和对照工具。示波器继续使用成片监视器旁的入口。返回「剪辑」恢复完整多轨视口。工程没有可编辑片段时，「节点」提供返回时间线选择片段的入口。

## 横竖屏工作区

| 区域 | 竖屏编辑 | 横屏编辑 | 横屏全屏预览 |
| --- | --- | --- | --- |
| 顶栏 | 工程菜单、当前序列、撤销／重做、导出 | 与桌面共用 Edit／Nodes 切换、项目工具和两侧面板开关 | 点按画面显示返回、当前序列、时间码 |
| 监视器 | 顶栏下方按序列画幅适配。横版优先贴合可用宽度，较窄画幅居中显示，画面区最高占安全区内可用高度的 50% | 中央按画幅适配，素材或节点库在左侧，检查器在右侧。窄横版一次展开一个侧栏 | 贴合安全区内最大可用画幅，默认收起控件 |
| 播放控制 | 监视器正下方。逐帧、播放／暂停、时间码、全屏 | 位于监视器下方 | 点按显示逐帧、播放、进度和退出 |
| 时间线 | 占据下半屏剩余空间。固定标尺和轨头，轨道可纵向滚动 | 跨整屏宽度放在下方，拖动分隔线调整高度。平板使用放大的触控轨头 | 退出预览后恢复原视口 |
| 工具 | 底部常驻「素材」「剪辑」「节点」。「剪辑」和「节点」在上方显示图标工具行，「素材」把这行空间留给素材列表 | 工作区入口在顶栏，时间线工具紧贴标尺 | 通过返回键或画面上的退出按钮回到编辑 |

默认打开剪辑工作区。底部「素材」打开素材浏览，「节点」保留当前片段并打开节点工作区。点片段后用「属性」编辑片段。工程菜单管理文件、恢复和会话状态，序列标题管理序列，导出入口汇总交付与队列。

| 操作归属 | 竖屏 | 横屏 |
| --- | --- | --- |
| 成片监视器 | 预览下方显示示波器、安全区、变换手柄、总输出电平及符合条件的多机位入口 | 放在监视器标题栏或传输控制旁。触屏和窄监视器用示波器按钮，较宽的鼠标布局提供下拉选择 |
| 混音 | 总输出电平打开全轨混音，音频轨头打开单轨控件 | 相同入口。可用宽度达到 1440 逻辑像素时，全轨混音停靠右侧，播放和时间线仍可操作 |
| 时间线 | 标尺旁直接提供 Fit、吸附、标记、多选、精剪模式和关键帧。**Timeline view** 收纳缩放、概览和时间线优先 | 宽横屏保留直接缩放、概览与鼠标精剪模式。窄横屏使用 **Timeline view**，横屏触控用标尺旁的多选和 **Trim tools**。较矮的横屏把底部的标记和关键帧移到标尺上方，保留可操作的轨道 |
| 片段 | 常用的 **Split**、**Properties** 和 **Delete clip** 常驻。相邻的 **Delete options** 提供波纹删除 | 宽横屏保留直接波纹删除及侧栏检查器。窄横屏在时间线工具条打开属性和删除网格 |
| 切点 | 点相邻切点打开 **Cut**，或选左侧片段后用 **Edit outgoing cut** | 点切点或从 **Properties → Time → Open Cut Inspector** 进入，保留两侧对照、循环回放和叠化草稿预览 |
| 素材与创建 | **Add** 通往素材库、标题、字幕和 SRT 导入。轨头旁加轨，源监视器负责插入和覆盖 | 宽横屏保留直接创建快捷按钮。源监视器保留当前源范围和连续铺片入口 |

示波器面板自带切换类型与关闭按钮。工具网格保持一层，最多三列，每项同时显示图标和名称。竖屏选择标尺上的标记后，可从 **Marker options** 改名或移除。

<img src="../../docs/images/readme/mobile-media-library.webp" alt="素材页的列表直接延伸到底部导航" width="260"> <img src="../../docs/images/readme/mobile-edit-tools.webp" alt="从标尺旁打开 Timeline view，显示缩放、概览和时间线优先网格" width="260">

<img src="../../docs/images/readme/mobile-mixer.webp" alt="剪辑工作区弹出全轨混音面板，预览与时间线仍在上方" width="260">

竖屏属性面板初始约 40% 高。素材源预览、复杂节点图、关键帧曲线、WGSL、文本粗剪与长表单可进入全屏编辑页。横屏空间足够时，相同的面板停靠在右侧，目标宽度约 260–320 逻辑像素。一次只显示一个主面板，复杂编辑页可随时全屏展开。

### 竖屏监视器尺寸

画面高度取三个值中的最小值：可用宽度 ÷ 序列宽高比、安全区内可用高度 × 50%、扣除固定控件和时间线最低高度后的剩余高度。高度只计算画面区域。顶栏、播放控制和工作区导航各占 48 逻辑像素，监看、时间线工具、标尺和片段工具行各占 44。竖屏编辑按两条各 48 高的可见轨道预留空间，更多轨道可滚动。素材工作区将图标工具行的高度留给素材列表。打开软键盘或使用大字号时，按实际控件高度重新计算，优先保留当前输入和可操作的时间线。

以安全区内 390 × 760 为例，16:9 成片宽 390、高约 219，占可用高度约 29%。9:16 成片高约 344、宽约 194。安全区内 360 × 600 时，预览高约 184，仍留出工具、标尺和可滚动轨道。成片监视器跟随序列画幅，在切换选中片段时保持尺寸稳定。源监视器可按源素材画幅独立适配。

时间线需要显示更多轨道时，可通过「Timeline view → Toggle timeline priority」将画面上限切到可用高度的 35%，并可返回默认尺寸。检查构图、字幕和遮罩细节可进入全屏预览。优先模式下，空间预算仍会缩小较矮窗口的画面。

### 横屏审看与编辑

![横屏全屏审看布局。16:9 画面居中，点按画面可显示退出、进度条、时间码和播放控制。](../../docs/images/mobile-fullscreen-preview.png)

首版提供完整竖屏编辑和全屏审看。将「全屏」放在监视器旁。横版序列在平台允许时进入横屏全屏，竖版序列进入竖屏全屏。系统方向锁定时按当前方向全屏适配。点按画面显示或收起控制层，拖动进度条或点逐帧按钮寻帧。退出恢复之前的工作区，全屏中的主动寻帧带回编辑时间线，片段选择与工具保持原样。

横版编辑的当前宽度下限为 580 逻辑像素。横屏触控的时间线工具栏使用图标。工具栏低于 950 逻辑像素时，通过一层网格打开创建操作、波纹删除和时间线视图。左右栏同时停靠需要 1120 逻辑像素。转屏验收覆盖播放状态、播放头、序列、素材源区间、主选片段、时间线锚点、节点图视口和面板草稿。若转屏时仍抓着手柄，取消尚未提交的这次拖动。

## 触控和精确编辑

| 操作 | 触控交互 | 精确入口 |
| --- | --- | --- |
| 定位与缩放 | 点标尺寻帧，拖标尺连续寻帧。时间线主体单指平移，双指以捏合中心对应的时间缩放 | 逐帧按钮、可输入的时间码、缩放加减和适合序列 |
| 选择与移动 | 点片段选中。拖已选片段中央的移动手柄，可跨轨。从标尺旁开启多选，逐个点选 | 属性中的起止帧与源区间。跨轨时显示目标轨、吸附点和冲突 |
| 修剪与淡化 | 只给选中片段显示左右修剪手柄。短片段优先把手柄排到片段外，独立音频淡化进入专用模式 | 「属性 → 时间」按帧或采样填写。修剪不够宽时提供「精修」面板与逐帧按钮 |
| Ripple、Roll、Slip、Slide | 删除按钮旁可波纹删除。标尺旁可切换 Slip、Slide 或普通移动。Roll 在切点检查器内调整相邻片段的共同切点 | 片段属性提供精确的帧数或源偏移入口 |
| 直接调整画面 | 从预览旁打开变换手柄。用「属性 → 变换／遮罩」编辑具体参数。拖动前高亮目标，在安全区内显示操作值 | 位置、缩放、旋转、裁切、透明度、遮罩形状和顶点都有数值输入 |
| 节点图 | 点选节点，拖节点标题移动，空白处平移，双指缩放。连线可依次点输出端与兼容输入端 | 「连接」列出可用节点与端口，支持键盘或读屏使用。选中边后提供重连与删除 |
| 关键帧与曲线 | 帧列表与时间轨双向选中。进入多选后可成组移动，曲线页提供 Bezier 手柄 | 逐帧定位、时间和值输入，插值模式用带文字的选项 |

常用触屏控件使用 44 或 48 逻辑像素高的命中区，密集编辑手柄通过外扩或进入独立工具避免重叠。时间轴的短片段保留基于时长的真实几何，放大后可直接点选，也可从播放头附近的片段列表选取。吸附同时显示吸附参考线与命中对象，有条件时提供轻触反馈。长按只作为已存在操作的快捷入口，所有动作都有可见菜单或按钮。

拖动只更新预览，松手才按现有规则提交一次可撤销编辑。第二根手指在手柄手势锁定前加入时，可转为缩放。手势锁定后由当前工具持有，系统取消、失焦或旋转会清理临时覆盖层。数值表单随系统键盘调整可用高度，草稿保存在对应对象下，切换对象时提供应用或丢弃入口。

## 完整功能入口

表内入口对竖屏和完整横屏编辑通用。「更多」指当前工具或对象的菜单。实际可用条件沿用现有选区、轨道锁定、解码和渲染约束。

| 功能 | 手机入口和操作 |
| --- | --- |
| 工程与历史 | **工程菜单** → 新建、打开、重命名、保存、另存为、恢复自动保存、丢弃恢复记录、打开前一版本。顶栏提供撤销／重做，未保存状态显示在工程菜单入口 |
| 素材与代理 | **素材** → 从系统文件选择器或相册多选导入视频、图片和音频，按名称搜索，显示离线及失败项。素材菜单可重连单个素材或扫描授权目录、准备单个或全部代理、取消生成、切换代理与原片 |
| 源监视器 | **素材 → 选中素材** → 源预览、逐帧、按帧定位、实际 PTS、入点／出点与清除。选目标视频轨，关联音频可自动分轨、仅视频或指定轨，再选添加、插入或覆盖 |
| 多轨与多选 | 轨头旁的 **Add video track** 创建视频轨。素材从素材卡片或源监视器放置。点轨头选择目标，轨头菜单提供重命名、重排、删除、可见、锁定、同步波纹与视频混合模式。选中片段后可跨轨移动、增减多选、分割与提取删除 |
| 精剪与转场 | 剪辑工具、标尺和切点分别提供删除、模式切换、滚动剪切和叠化。**Properties → Time** 提供精确修剪、变速和源区间。标尺工具提供标记新增、重命名、跳转和移除 |
| 序列与多机位 | **序列标题** → 切换、新建、复制、重命名、嵌套源序列、画布尺寸、有理数帧率、ACEScg 与 HDR 监视。源监视器可登记最多四个同步点。成片监视器的 **Camera angles** 显示同步画面、在播放头切换或整段替换；序列菜单可清空同步 |
| 标题、字幕与转录 | **剪辑 → 添加** 创建标题／字幕并编辑文字、标题大小和时间，提供 SRT 导入。SRT 导出在交付菜单或宽横屏时间线快捷按钮。**素材菜单 → 本地转录** 提供本地模型状态、语言配置、启动／取消、搜索、跳转、勾选保留，一键生成带链接音频和字幕的独立粗剪序列 |
| 变换、遮罩与跟踪 | **剪辑 → 属性 → 画面** 提供位置、缩放、旋转、透明度、曝光、裁切与重置。**遮罩** 提供矩形、椭圆、多边形、中心、尺寸、羽化、顶点，前向跟踪、含缩放旋转的跟踪、取消、清除与指定帧纠偏 |
| 动画与效果关键帧 | **属性 → 关键帧** 提供变换、裁切、透明度、连接效果的浮点参数，添加或删除、成组选择和移动、复制／粘贴、编辑数值及原有插值选项。曲线全屏页提供 Hold、Linear、Smooth、Bezier 与控制柄 |
| 节点搭建与自定义 Shader | **节点 → 添加／画布** 提供可搜索分类效果、缩略图、Color／Filter／Distortion／Blend、Constant、Math、Person Matte、WGSL Shader。图编辑含多选、全选、复制粘贴、连接、重连、删边、移除、旁路。节点属性提供表单、标签、输出尺寸、Uniform、WGSL 代码、应用／舍弃草稿与编译错误定位 |
| 调色与监看 | **节点 → 参数** 提供基础校色、HDR 区间、曲线、RGB Mixer、CUBE LUT 与相应旁路和重置。成片监视器可打开示波器。节点的 **监看** 提供中间节点／最终输出、原始／结果分屏、参考静帧保存／切换／对照／曝光匹配／删除。**版本** 提供选择、重命名、复制、移除、复制／粘贴调色。**序列 → 色彩** 提供轨道和序列曝光、饱和度 |
| 音频 | **剪辑 → 音频轨头** 打开单轨控件，成片监视器的 **Audio mixer** 显示全部音轨。面板提供总输出电平、削波、轨道电平、静音、独听、增益、锁定和同步波纹。片段属性提供链接状态、解除链接、片段增益、音频时间与源采样、淡入淡出及交叉淡化。独立音频保留波形、移动、修剪、分割和删除 |
| 导出与交换 | **导出** → MP4 SDR H.264 或 HDR10 PQ／HLG HEVC，序列区间、分辨率、帧率、码率、系统保存位置、立即导出、取消或加入队列。支持 ProRes 422 HQ SDR 母版、24-bit PCM 混音／分轨及 LUFS、dBTP 参数和报告。提供 SRT 与 OTIO 导出，**序列 → 交换** 提供 OTIO 导入与限制提示 |
| 后台任务 | **导出 → 队列** 列出等待、运行、已完成、失败、取消与中断，支持开始串行队列、取消、重试。恢复后显示中断状态。素材代理、识别、跟踪及模型准备在各自入口显示进度、结果和适用的取消动作 |

## 竞品体验差距与验收

以 Premiere 手机端为触控基线，剪映／CapCut 为短视频制作基线，DaVinci Resolve 的 Cut、Color、Fairlight 为精修与专业监看基线。横版和竖版跑同一组任务。每次记录能否完成、从选中对象到开始操作有几步、能否在提交前看到或听到真实结果、取消后能否回到同一上下文。功能入口核对 Studio 工程与自动化场景，竞品行为核对官方指南。

| 任务 | 功能缺口 | 现有操作摩擦和反馈缺口 | 优先验收 |
| --- | --- | --- | --- |
| 浏览长素材与铺片 | 缩略图连续浏览 | 源监看提供波形、拖动定位、入出点和连续插入／覆盖。时间线概览显示视频和音频区段，拖动后居中定位并保留缩放 | 连续放入三段后核对源位置与入出点，使用概览在 1,800 个剪辑中跳转并返回 |
| 修剪、切点和转场 | 放大波形、更多转场 | 从切点打开 A/B 同屏，查看出点前一帧和入点帧。循环回看已保存的切点，叠化可在应用前试看中心帧 | 对照 A/B 的真实素材像素，观察循环至少两次，比较预览、撤销和独立解码的成片 |
| 速度和运动 | 可编辑速度曲线、定格、倒放、光流重定时 | 已有固定变速、属性关键帧和曲线，但播放速度不能按时间编排；高级关键帧视图和属性值之间要切换 | 在一个片段上完成减速、停顿和恢复，预览与成片的帧序一致 |
| 画面调整与重构图 | 通用主体自动重构图、普通素材稳定 | 已有手动变换、跟踪遮罩、全景姿态和锁平。节目监看的安全区可显示画面 5% 与标题 10% 内边距。常用动作与参数仍分在画面工具或节点中 | 16:9 和 9:16 两种构图能直接比较，调 FOV、防抖或遮罩时仍能定位与回看 |
| 效果、调色与节点 | 可试听／试看的转场目录、可复用参数预设 | 节点目录提供 `Try effects on clip`，用当前镜头试看片段效果，支持取消或一次应用。节点画布、参数、中间输出、示波器和参考静帧继续复用同一监视器 | 对当前镜头对比三种效果，试看期间工程历史保持原样，应用一次只新增一条撤销 |
| 标题、字幕与文字剪辑 | 当前序列一键转字幕、批量纠错和统一样式、文字版原序列精剪 | 已有本地转录、从素材生成粗剪、单条字幕和 SRT；先转录素材再生成新序列，对已经剪完的采访会绕远 | 对当前序列生成字幕，在画面上核对断句、位置与安全区，逐条改字后对照原音 |
| 音频、配音与混音 | 时间线旁白录制、人声增强／降噪、对话与音乐分离、音乐自动避让 | 已有波形、淡入淡出、交叉淡化、静音独听和响度交付；独立编辑与总混音之间上下文不显眼，处理后的前后试听缺少统一入口 | 保持同一段落和增益基准，切换干声与处理后声音，试听结果与导出一致 |
| 素材管理、代理和多机位 | 更丰富的素材分组、连续浏览和更大规模的多机位管理 | 已有搜索、离线重连、一般及相机代理、手动同步；代理切换原因、配对失败以及多机位选中范围仍依赖分散状态 | 从离线代理继续编辑，在切回原片时核对同一帧和同一机位 |
| 交付与发现结果 | 目的地联动、从任务直接打开成片 | MP4 对话框提供匹配序列、紧凑分享和高质量 1080p。修改选项时同步显示输出尺寸、帧率、帧数与视频大小估算。代表帧按导出帧率取首帧、中间帧和末帧 | 对照导出前的尺寸、帧率、帧数和代表帧与真实成片，确认打开和关闭代表帧时不移动播放头 |

精修与切点以 [DaVinci Resolve Cut](https://www.blackmagicdesign.com/products/davinciresolve/cut/) 和 [Premiere 手机转场](https://helpx.adobe.com/premiere/mobile/clip-effects-and-fill/effects-and-transitions.html) 为参考。速度曲线、画幅、去背景、调色和音频处理参考 [CapCut 编辑指南](https://www.capcut.com/resource/how-to-use-capcut) 和 [Premiere 手机功能指南](https://helpx.adobe.com/premiere/mobile.html)。字幕和文字剪辑参考 [CapCut 字幕编辑](https://www.capcut.com/help/auto-captions-in-capcut) 和 [Premiere 文字剪辑](https://helpx.adobe.com/premiere/desktop/edit-projects/edit-video-using-text-based-editing/overview-of-text-based-editing.html)。交付参考 [Premiere 手机导出](https://helpx.adobe.com/premiere/mobile/export-files/export-video.html)。

横版和竖版使用相同的工程和编辑对象。切点循环默认覆盖切点前后各半秒，遇到序列边界时缩短。安全区是节目监看的叠加层。导出代表帧使用已保存的工程、原片和输出采样节奏，只以较小尺寸显示画面，HDR 代表帧经编辑器的 SDR 监看变换呈现。

| E2E 用例 | 核对的交互结果 |
| --- | --- |
| `Empty native window` | Android 原生窗口可拉高时间线，仍能打开示波器。横竖屏往返保留播放头、精剪模式和选中片段 |
| `Mobile workspace edits and exports through the native editor` | 监看、标尺与片段工具在对应区域，打开示波器后可继续编辑原片段的画面属性 |
| `Mark a source range, insert it to selected audio and video tracks, then overwrite video only` | 源监看出现真实素材的音频波形，拖动改变源帧。连续三次插入／覆盖后源帧保持，保存的片段位置和长度正确 |
| `Dissolve real adjacent media in scrub, playback and independently decoded MP4` | 出点和入点的画面同时可见，切点循环经过两次回绕，试看叠化与提交后的监看及导出相符 |
| `Scroll and edit a late clip in an 1,800-cut timeline without mounting every clip` | 概览能跳到远处并返回，时间线仅挂载视口附近片段，后段编辑可撤销 |
| `Author and import multiline subtitles and burn in only their scheduled MP4 frames` | 安全区能开关，内外框尺寸对应标题与画面边距。独立解码核对字幕只出现在应有帧 |
| `Export with a scaled resolution, a different cadence and a bitrate preset` | 预设切换与自定义设置匹配摘要，首中末代表帧对应实际输出节奏。关闭审看后播放头保留，独立解码核对真实输出尺寸、帧率和每帧 |
| `The real catalog Invert transforms red GPU video to cyan` | 在当前镜头上依次试看灰度、阈值和反相，核对真实画面以及保存的图不变，取消恢复原画面，单次应用之后可一步撤销和重做 |
| `Read live histogram, waveform, RGB parade and vectorscope from the program monitor` | 核对红蓝素材的实际信号，从图窗切换类型，在 Edit 和 Nodes 之间保留示波器并直接关闭 |
| `Audio gain, mute and linked trim persist and affect the rendered mix` | 触控混音面板可直接应用输入的增益，验证单轨音量、静音、关联片段修剪和成片中实测的两个频率 |

桌面与移动端用例名称通过 `node scripts/test-video-editor-mobile-ui.mjs --audit` 对照。运行报告记录每条用例的通过、失败和硬件限制。差距表仍列出后续要落实的功能，验收需一并覆盖入口、预览和取消或撤销结果。

## 原生接入与验收

iOS 和 Android 沿用 Studio 的紫色标志和深色底。iOS 的 AppIcon 由 Xcode 资产目录编译。手工组装真机测试包时，在签名前执行 `node scripts/video-editor-ios-icon.mjs <App 路径> iphoneos`。Android 测试 APK 的打包脚本会自动加入自适应启动器图标。

在现有原生编辑器中用 `npm run dev:video-editor -- --mobile-ui` 打开 390 × 760 的手机工作区，也可传入 `--project FILE.oqvideo.json`。该模式使用桌面宿主上的真实素材、工程、GPU 预览和交付服务。桌面窗口通过调整宽高模拟手机全屏旋转，退出后回到原始尺寸。iOS 和 Android 的安全区、系统旋转、文件选择器、视频解码与编码需要移动平台接入后在设备上验收。

移动布局在同一个 Slint 编辑窗口里重新排布共用的监视器、时间线和检查器，沿用 Rust 工程模型、编辑历史、渲染和交付。竖屏编辑与全屏审看使用同一个活动序列及播放头。时间线按真实帧与采样位置计算视口，移动手势生成现有编辑命令。用 UI 自动化构建运行 `node scripts/test-video-editor-ui.mjs <binary> --mobile-only`，可验证原生编辑器中的手机工作区。

手机平台接入需要处理文件权限、临时副本和离线后重连。解码、HDR 显示与编码、音频输出、后台执行、本地 Whisper／Person Matte、母版编解码和文件共享均为平台实现与真机验收项。

### 素材库与原后缀导入

媒体页显示工程素材库。素材导入并验证成功后才可以加入时间线。桌面使用 `rfd` 取得文件路径，通常保留文件原位。iOS 和 Android 使用系统文件选择器取得用户选中的文件，再复制到 Studio 的 `Imports` 目录。工程引用这份副本，允许重启和离线编辑。交付输出和把成片保存到系统相册是独立操作。

「媒体 → 导入素材 → 浏览」接受文件提供方标记为通用数据的项目。导入器验证容器、轨道、首帧和支持的相机标定，文件保持原后缀。普通视频和相机素材使用同一个入口，单选一次即可导入原片。选择同一录制的相机代理后，会与已导入的原片配对，并继续使用同一个素材和片段图。Osmo 360 按 OSV／LRF 同名文件归组，Insta360 X4 按 INSV／LRV 的录制编号归组。先选代理时，Studio 保留已选文件，并提示选择配套原片。预览可以切换，导出使用原片。已有工程和相同文件名的副本不得被新导入覆盖。

单选复制是当前跨平台入口。目录授权、原地引用、系统相册入口和系统文件多选另行接入。外来工程如果引用了原目录中的素材，导入工程后可能需要重新链接。

iPhone 17 Pro 模拟器已验证通过系统「文件」导入 JPEG、取消后恢复对话框、保存工程后重启并重新打开、将已有工程另存为副本，以及未保存项目的确认操作。

Android 测试 APK 通过 NativeActivity 启动，真机运行 Slint 编辑器和 Vulkan 预览。正式 Android 构建保留节点参数和预设。启用 `ui-automation` 的开发构建还提供用于验证编译、撤销和保存的多行 Shader 输入框，使用 Slint 的原生文本控件。

### 移动视频硬解

SDR 视频预览接入了 H.264 和 HEVC 硬解。Android 10 及以上通过 MediaCodec 选择系统标记为硬件加速的解码器。iOS 17 及以上通过 AVFoundation 按源时间戳定位样本，并要求 VideoToolbox 创建硬件会话，随后检查硬件状态。两端在硬件不可用时返回错误。iOS 的解码表面通过与 macOS 共用的 CoreVideo／Metal 导入器进入 GPU，NV12 或 P010 在 GPU 上转换。各平台把合成后的 GPU 纹理交给 Slint 主监看。

Android 设备具备 Vulkan 1.1、`VK_ANDROID_external_memory_android_hardware_buffer`、`VK_EXT_queue_family_foreign` 和 YCbCr 采样时，MediaCodec 通过 NDK ImageReader 输出可供 GPU 采样的 `AHardwareBuffer`。Android 导入器等待解码栅栏，按驱动报告的格式和可见区域采样，在 Vulkan 中转色，再把纹理交给共用合成管线。Vulkan 结束采样后才归还解码图像。不具备这些 Vulkan 能力的设备仍使用 MediaCodec 硬解，解码像素经过 CPU 端 RGBA 缓冲上传。

Android 真机性能回归可将一段 20 秒、600 帧的 3840 × 2160 H.264 MP4 通过 `OPEN_QUARTZ_TEST_ANDROID_4K30_FIXTURE` 传给 `Play and pause real GPU video` 用例。用例从主监看计数器验证至少 29 fps、显示不少于 594 帧、抵达末帧且 CPU 像素拷贝为零，并把采样写入 `android-4k30-playback.json`。

移动端可导入单声道或双声道 PCM WAV、AAC 或带 AAC 音轨的视频，并用同一条混音路径播放和导出。SDR Rec.709 MP4 输出采用 H.264 和 48 kHz 立体声 AAC。Android 使用 MediaCodec 和 MediaMuxer。iOS 使用 AVFoundation 和 AudioToolbox。两端还可导出归一化的 24 位 WAV、时间对齐的分轨和响度报告。

HDR10 和 HLG 交付采用 HEVC Main10。Android 优先选择系统硬件编码器，若该设备没有可用的 Main10 编码器，测试 APK 使用 Kvazaar 编码并通过 MediaMuxer 封装。视频输入继续使用硬解。Samsung SM-P610 的 Exynos 解码器通过 P010 接口暴露拆分缓冲中的高 8 位，其他设备的标准 P010 路径保留全部 10 位。Android 原生监看窗口使用独立的 GPU Surface，显示能力和色彩空间不足时采用 SDR 映射。

ProRes 422 HQ MOV 使用 48 kHz 立体声 24 位 PCM。Android 测试 APK 通过独立的 FFmpeg 原生库编码和封装，iOS 使用 AVAssetWriter。移动端 Whisper 在本机从导入视频提取音频，首次使用时选择本地 GGML 模型。Person Matte 使用 GPU 驻留推理。零拷贝仍待接入。

Android 真机的 Exynos H.264 和 HEVC 解码器已验证导入、时间戳、前后定位以及连续播放到末帧的预览像素。Studio 的开发签名测试包已在 iPhone 15 Pro 安装并启动。iPhone 真机诊断使用 Studio 的导入、VideoToolbox 硬解和 Metal 预览路径，H.264 和 HEVC 均通过首帧导入、第 20 帧定位、返回首帧，以及连续播放到第 29 帧的时间戳和像素检查。iOS 模拟器仍会拒绝硬解请求。同一 Apple 解码实现也已在 Mac 的 VideoToolbox 硬件会话验证两种格式的色块、时间戳、前后定位与末尾帧。

### 四端发布

从 `package.json` 读取 Studio 版本，推送与之匹配的 `v<version>` 标签会启动 Studio Release 工作流。工作流构建 Windows x64、macOS ARM64、Android ARM64 和 iOS ARM64，并在验证四个安装包后一起公开 GitHub Release。

Android 签名使用仓库 Actions Secrets 中的 `STUDIO_ANDROID_KEYSTORE_BASE64`、`STUDIO_ANDROID_STORE_PASSWORD` 和 `STUDIO_ANDROID_KEY_PASSWORD`。后续 APK 需沿用同一把签名密钥和 `org.openquartz.studio` 包名。iOS 使用 `STUDIO_IOS_P12_BASE64`、`STUDIO_IOS_P12_PASSWORD` 和 `STUDIO_IOS_PROFILE_BASE64`。描述文件需覆盖 `org.openquartz.studio`、所用证书和测试设备。其他设备需要使用自己的 Apple Development 签名重签。描述文件过期后需更新对应的 Actions Secret。

### 移动端测试

两端都在自己的系统上运行 Rust 测试二进制，默认执行包括 `#[ignore]` 标记在内的全部测试。Android 通过 ADB 启动，iOS 通过模拟器安装并启动测试 App。设置 `VIDEO_EDITOR_DESKTOP_UNIT_LOG` 指向 `npm run test:video-editor` 的完整日志时，运行器会比对桌面和移动端实际执行的测试名称。

```sh
npm run test:video-editor:mobile:unit -- ios booted
npm run test:video-editor:mobile:unit -- android DEVICE_SERIAL
```

移动 E2E 从两套桌面 Studio 用例读取功能清单。每条移动用例使用相同的用例名称和对应的移动端操作。失败和缺项都进入 `result.json`。iOS 模拟器清单通过时会记录 `profilePassed`，需要真机的用例标为 `requires-device`，全部用例通过后才记录 `passed`。

`npm run test:video-editor:mobile:ui -- --audit` 在没有设备或测试包时也能检查桌面到移动端的映射，CI 会检查缺项和重复名称。当前清单有 148 条桌面对应用例和 1 条手机下拉控件用例。

全景用例沿用桌面测试的相机素材环境变量。用 `OPEN_QUARTZ_X4_MOTION_FIXTURE` 和 `OPEN_QUARTZ_X4_PROXY_FIXTURE` 指定带姿态数据的 INSV 和配套 LRV，用 `OPEN_QUARTZ_DJI_OSV_FIXTURE` 和 `OPEN_QUARTZ_DJI_LRF_FIXTURE` 指定匹配的 DJI 主片和代理。用 `OPEN_QUARTZ_DJI_UNPAIRED_OSV_FIXTURE` 指定单独导入的 OSV。用例会把有配对关系的文件按原名放在同一目录；单独导入时只放 OSV。无效文件和不匹配的文件由运行器生成，不需要相机样本。

Android 设备如果无法硬解 X4 的 3840 × 3840 镜头轨，可以通过匹配的 LRV 编辑。用例验证代理配对、离线播放和原片交付限制，并把该设备无法完成的原片画面比对和成功交付标为 `requires-device`。报告的 `passed` 要求执行全部原片步骤。

测试 X4 参数时也可以用 `VIDEO_EDITOR_X4_PARAMETER_PROJECT` 指定已配对 LRV 的工程。默认使用 `OPEN_QUARTZ_X4_PROXY_FIXTURE`，可用 `VIDEO_EDITOR_X4_PARAMETER_PROXY` 指定同画面的兼容代理做控件回归。

```sh
npm run build:video-editor:mobile -- ios-sim
npm run test:video-editor:mobile:ui -- ios booted \
  apps/open_quartz_video_editor/target/aarch64-apple-ios-sim/debug/open_quartz_video_editor

# 真机包使用 iOS ARM64 构建、ui-automation 和开发签名。
npm run build:video-editor:mobile -- ios
npm run test:video-editor:mobile:ui -- ios-device DEVICE_UDID \
  test-results/StudioHardwareAcceptance.app

npm run build:video-editor:mobile -- android test-results/StudioMobileTest.apk
npm run test:video-editor:mobile:ui -- android DEVICE_SERIAL test-results/StudioMobileTest.apk
```

真机 iOS 跑测通过 CoreDevice 在开发签名测试包的沙盒传递请求，Slint 监听仍限于手机本地。启动前检查设备是否已解锁。每条用例的工程、素材、恢复快照、导出队列和代理缓存用独立目录，同一用例内重启则保留这些数据。测试结束清理本次工程和临时文件。排查单条失败可追加 `--case "用例标题"`。单条重跑会在报告中保留其余未执行用例。

iOS 模拟器的自动化构建让 VideoToolbox 在没有硬解时解码真实素材，以验证剪辑、调色、代理和交付。设置 `OPEN_QUARTZ_SIMULATOR_VIDEO_DECODE=0` 可复验模拟器硬解入口的拒绝行为。真机与正式构建始终要求并核实硬解。对只涉及部分真机步骤的用例，报告也记录在模拟器上已完成的步骤。原生 ProRes 编码不可用时，OTIO 往返、重连和无效转场仍在模拟器验收。

装有 `libimobiledevice` 和 `libplist` 时，可复用 AFC 沙盒连接传递自动化请求。将编译出的工具路径设为 `VIDEO_EDITOR_IOS_AFC_RELAY`，将设备硬件 UDID 设为 `VIDEO_EDITOR_IOS_AFC_UDID`。AFC 中断后在隔离目录里用 CoreDevice 重跑该用例。

```sh
clang scripts/video-editor-ios-afc-relay.c -o test-results/ios-afc-relay \
  $(pkg-config --cflags --libs libimobiledevice-1.0 libplist-2.0)
```

Android 真机用例各自从干净的测试应用数据开始。同一用例内的重启会保留工程和缓存。USB 自动化的请求断开后，运行器会重新准备该用例的数据并重跑，在报告中保留每次断开记录。

共享的预览和播放单元测试在桌面继续使用 H.264 夹具，验证硬解时间戳和零拷贝。移动单元测试用 PNG 夹具在实际 GPU 上验证画面、合成、时间线和请求取消。移动 H.264 和 HEVC 硬解使用对应的设备 E2E 验收。

iPhone 模拟器和 Android 真机各通过 79 条单元测试，均为 0 条跳过。两端执行的测试名称与桌面完整清单一致。

移动端运行器为 138 条桌面 E2E 用例登记了一一对应的同名场景，包含手机工作区的竖屏编辑、横屏审看和竖版交付。Samsung Galaxy Tab S6 Lite（SM-P610，Android 13）通过 USB 使用同一份测试 APK 跑完全部 138 条，用例全部通过。验收覆盖 H.264 和 HEVC 硬解、SDR、HDR10、HLG、AAC、ProRes 422 HQ 和 CUBE LUT 交付，以及从真实语音生成粗剪与字幕。人像抠像用例完成跨剪切合成、工程重开、78 帧 MP4 导出和独立解码像素验证，导出在该平板上约耗时 21 分钟。

iOS 的 138 条 E2E 全部通过，其中 132 条在 iOS 26.5 模拟器通过，6 条在 iPhone 15 Pro 上通过。真机覆盖 H.264 和 HEVC 硬解导入、逐帧定位和播放、带 AAC 的硬解播放、PQ 和 HLG 的 10 位硬解监看、素材重连后恢复硬解、同时使用多个硬解片段，以及 ProRes 422 HQ 和 48 kHz 立体声 24 位 PCM 母版。ProRes 用例中的 OTIO 往返、重连和无效转场也在模拟器验证。各次运行的 `result.json` 记录设备、用例状态和自动重跑记录。这一轮首次尝试的 Android 模拟器配置未能初始化 Vulkan。界面回归使用支持 Vulkan 的 Android 模拟器配置，硬解性能仍按真机用例验收。

完整语音回归通过 `OPEN_QUARTZ_TEST_TRANSCRIPT_AUDIO` 指定 JFK WAV 夹具，通过 `OPEN_QUARTZ_WHISPER_MODEL` 指定本地 Whisper GGML 模型。`OPEN_QUARTZ_TEST_PERSON_MATTE_MODEL` 可指定用于人像抠像回归的 `u2netp.onnx` 文件。运行器验证抠像模型的 SHA-256，再将模型导入测试 App 的沙盒。Android 测试 APK 打包时用 CMake、Make 和 NDK 构建并嵌入原生库，依赖源码采用固定版本和校验值。移动构建脚本在独立目录为锁定版本的 Open Quartz SDK 应用 GPU 推理补丁。若已有含该版本的 Git 仓库，可通过 `VIDEO_EDITOR_CORE_SOURCE` 指定它以复用本地历史。

新导入的 CUBE LUT 和旧工程中的内嵌 LUT 均在渲染时使用 GPU 纹理查表。旧工程的原始采样值、域和节点连线保留在工程中。

`npm run build:video-editor:mobile -- android --native` 生成供 Android 应用打包的 NativeActivity 库。`npm run build:video-editor:mobile -- ios --native` 生成供 iOS 应用签名的 ARM64 可执行文件。iOS 应用的方向配置可同时声明竖屏和两种横屏，供全屏审看请求使用。

1. **竖屏端到端**。在小屏和大屏完成导入、源 In／Out、跨轨、精修、字幕、节点效果、音频混音、保存重开、MP4 导出。逐行验证上表功能可达，覆盖空工程、离线素材、锁定轨、任务失败与恢复。
2. **姿态与画幅**。用 360×640、390×844、844×390 和 640×360 尺寸开始验证。交叉覆盖 16:9、9:16、1:1 序列、刘海和系统方向锁。横屏全屏进出、编辑中旋转、软键盘打开时旋转，各自检查播放头、选区、草稿、足够的点击区和焦点还原。
3. **编辑准确性**。验证帧与采样边界、音画链接、轨道锁定、吸附、双指与单指冲突、短片段手柄、重复撤销／重做。旋转取消尚未提交的手势时，工程历史保持一致。
4. **媒体与交付**。用真实设备验证播放与导出像素、音画同步、权限失效后的重连、内存压力、退后台和恢复。设备限制在命令入口展示具体原因，提供可用预设或恢复路径。
5. **可访问性**。检查大字号、屏幕阅读器、对比度和外接键盘。节点连线、关键帧调整、轨道重排和时间定位均有带文字的非拖拽路径。

现有功能与实现入口见 [编辑器使用文档](README.md)、[桌面 Slint 界面](ui/editor.slint)、[编辑器控制器](src/controller.rs) 和 [片段渲染管线](RENDER_PIPELINE_EDITOR_DESIGN.md)。
