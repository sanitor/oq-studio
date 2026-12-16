# 08 节点效果与参数索引

[返回目录](README.md)

以下名称按 Studio 的效果目录排列。连接的是当前片段的纹理或参数端口。单输入多用于串联，双输入可用同一片段的两个不同处理分支。跨时间线轨道的图层合成由 Edit 管理。[建立和编辑节点图](05-color.md#建立和编辑节点图)

## Composite 和内置处理

| 节点 | 端口和用途 |
| --- | --- |
| Clip Source / Output | 片段默认的源和最终输出，可选中监看的只读端点 |
| 360 Stitch | 相机素材自动生成的拼接入口，包含投影与机型适用的稳定控制。[全景投影参数](06-special.md#投影重构图和稳定) |
| Blend | base 接底，overlay 接上层图像，amount 0–1 乘上层 alpha，默认 0.5 |
| Luma Mask | base 接原图，matte 接遮罩图。根据后者的亮度及 alpha 改变 base 的透明度。amount 0 保留 base 原透明度，1（默认）应用完整亮度遮罩 |
| Person Matte | 接人物图像，产生基于内置模型的前景透明度。[人物抠像](06-special.md#人物抠像) |
| Color Corrector | 分阶段调色。[控件、单位和默认值](05-color.md#color-corrector) |
| CUBE LUT | 从 **Import CUBE LUT** 添加由工程内嵌的三维 LUT。[文件要求](05-color.md#导入-3d-lut) |

## Color

| 效果 | 用途和参数 |
| --- | --- |
| Invert | 反转 RGB |
| Grayscale | 用亮度生成黑白画面 |
| Brightness/Contrast | brightness 加亮度（建议 −1 至 1，初始 0），contrast 缩放对比度（建议 0–4，初始 1） |
| Hue Rotate | angle 以弧度旋转色相，一圈为 2π |
| Threshold | threshold 设亮度阈值，建议 0–1，初始 0.5 |
| Sepia | 暖棕单色风格 |
| Field Color Map | 用预设色带重映射输入场，适合调试或伪彩显示 |

## Filter

| 效果 | 用途和参数 |
| --- | --- |
| Resample | 直通取样，适合改变节点输出尺寸 |
| Sobel Edge Detection | 找亮度边缘。intensity 乘边缘强度，建议 0–5，初始 1 |
| Gaussian Blur 3x3 | 固定 3×3 高斯模糊 |
| Box Blur | 固定邻域的均值模糊 |
| Sharpen | strength 改锐化强度，建议 0–10，初始 1 |
| Emboss | 固定方向的浮雕边缘 |
| Pixelate | blockSize 指定马赛克块宽和高，单位是像素，默认 8×8 |

## Distortion

| 效果 | 用途和参数 |
| --- | --- |
| Twirl | radius 是作用半径（建议 0–1，初始 0.5），angle 是旋转角（弧度，建议 −10 至 10，初始 3） |
| Ripple | frequency 调波纹密度（建议 1–50，初始 10），amplitude 调位移量（建议 0–0.1，初始 0.02） |
| Displacement | displaceMap 接位移贴图，inputImage 接被变形图像。strength 调强度（建议 0–1，初始 0.1） |
| Barrel | k1、k2 调以中心为基准的径向二阶和四阶系数，建议 −1 至 1 |
| Pinch | radius 调作用范围（建议 0–1，初始 0.5），strength 调收缩或放射（建议 −2 至 2，初始 0.5） |

## Blend

这些效果用 inputA 和 inputB 两路纹理。对输入顺序敏感的效果可交换端口验证，特别是 Overlay 和 Soft Light。

| 效果 | 用途 |
| --- | --- |
| Add | 相加提亮 |
| Multiply | 相乘，突出深色 |
| Screen | 滤色叠加，提亮 |
| Overlay | 根据底图明暗应用不同混合关系 |
| Difference | 用绝对差显示两路画面的不同 |
| Exclusion | 创建与差值相近、对比更柔和的效果 |
| Soft Light | 按第二路对第一路做柔光调整 |

## 自定义 WGSL 和参数呈现

1. 在效果目录选择 **Custom Shader**，修改代码草稿并应用。Studio 的 Android 正式版界面提供内置预设和参数编辑，自定义代码入口取决于构建版本。
2. 声明纹理、采样器、Uniform 和片元输出。输入纹理、采样器与参数使用不同 binding。一个只调整 RGB 的例子如下。

```wgsl
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var imageSampler: sampler;
@group(0) @binding(2) var<uniform> gain: f32;

@fragment
fn main(@location(0) uv: vec2f) -> @location(0) vec4f {
    let color = textureSample(image, imageSampler, uv);
    return vec4f(color.rgb * gain, color.a);
}
```

3. 应用代码成功后把 **gain** 设置为 1 检查原图，再试 0.5 或 1.25。按需调整输出宽高，或使用自动尺寸。图中使用兼容的端口，外部文件资源、时间、反馈和交互式运行时输入不适用于片段图。
4. 标量按声明类型输入，浮点可以有滑块和范围，向量编辑各分量，整数适合作枚举。逻辑布尔参数用开关，条件支持的整数枚举可用下拉。修改代码可能改变端口，请复核连线，尤其是双输入、位移图和混合分支。
5. 工程内可为 Shader 节点的 **parameterDefinitions** 描述参数，以 Uniform 名为键。浮点可用 **bounds** 指定有限的最小、最大值，整数用 **options** 指定唯一整数码和显示名称。比如 **"Mode": {"options": [[0, "原图"], [7, "绿色"]]}** 配置两个整数选项。代码、逻辑值和表现层要使用一致的类型。

既有工程中的 Constant 或 Math 节点也可参与相容的端口连接，为着色器提供常量或运算结果。它们依工程已有图存在，Studio 的添加目录以本章列出的效果为准。

### 客户配置显示文案和控件

桌面可用 **--parameter-presentation FILE.json** 启动，按节点类和参数键配置默认呈现覆盖。覆盖可改显示名称、说明、选项名称、分组、兼容控件、滑块色带、步长和拖动区间。范围与控件仍受参数本身约束。下面的例子只改 Corrector 色温标签和帮助文本。内置类键含 **corrector**、**panorama** 和 **shader**。

```json
{
  "corrector": {
    "temperature": {
      "label": "冷暖",
      "description": "调整镜头的相对白平衡",
      "track": "temperature"
    }
  }
}
```

对自建项目或集成生成的节点，还可在节点数据里用 **parameterPresentation** 对单项字段设置呈现。客户端文件的覆盖在节点自带覆盖之后应用。

[上一章 交付、交换与排障](07-delivery.md) · [返回目录](README.md)
