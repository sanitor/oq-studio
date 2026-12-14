#include <android/api-level.h>
#include <android/hardware_buffer.h>
#include <android/native_window_jni.h>
#include <errno.h>
#include <media/NdkImageReader.h>
#include <poll.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <vulkan/vulkan.h>
#include "video_surface_shaders.h"

typedef struct {
    atomic_uint references;
    VkDevice device;
    VkRenderPass pass;
    VkSamplerYcbcrConversion conversion;
    PFN_vkDestroySamplerYcbcrConversion destroy_conversion;
    VkSampler sampler;
    VkDescriptorSetLayout set_layout;
    VkPipelineLayout pipeline_layout;
    VkPipeline pipeline;
    VkFormat format;
    uint64_t external_format;
    VkSamplerYcbcrModelConversion model;
    VkSamplerYcbcrRange range;
    VkFormat target;
} Converter;

typedef struct {
    Converter *converter;
    VkDevice device;
    VkImage image;
    VkDeviceMemory memory;
    VkImageView view;
    VkDescriptorPool descriptor_pool;
    VkFramebuffer framebuffer;
} FrameResources;

void oq_video_release_converter(Converter *converter);

void oq_video_release_frame(FrameResources *frame) {
    if (!frame) return;
    vkDestroyFramebuffer(frame->device, frame->framebuffer, NULL);
    vkDestroyDescriptorPool(frame->device, frame->descriptor_pool, NULL);
    vkDestroyImageView(frame->device, frame->view, NULL);
    vkDestroyImage(frame->device, frame->image, NULL);
    vkFreeMemory(frame->device, frame->memory, NULL);
    oq_video_release_converter(frame->converter);
    free(frame);
}

void oq_video_release_converter(Converter *converter) {
    if (!converter || atomic_fetch_sub(&converter->references, 1) != 1) return;
    VkDevice device = converter->device;
    vkDestroyPipeline(device, converter->pipeline, NULL);
    vkDestroyPipelineLayout(device, converter->pipeline_layout, NULL);
    vkDestroyDescriptorSetLayout(device, converter->set_layout, NULL);
    vkDestroySampler(device, converter->sampler, NULL);
    if (converter->conversion) converter->destroy_conversion(device, converter->conversion, NULL);
    vkDestroyRenderPass(device, converter->pass, NULL);
    free(converter);
}

static const VkImageSubresourceRange color_range = {
    .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .levelCount = 1, .layerCount = 1,
};

int oq_video_android_api_level(void) { return android_get_device_api_level(); }

int oq_video_create_reader(int width, int height, AImageReader **reader) {
    return AImageReader_newWithUsage(width, height, AIMAGE_FORMAT_PRIVATE,
        AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE, 3, reader);
}

jobject oq_video_reader_surface(JNIEnv *env, AImageReader *reader) {
    ANativeWindow *window;
    if (AImageReader_getWindow(reader, &window) != AMEDIA_OK) return NULL;
    return ANativeWindow_toSurface(env, window);
}

int oq_video_acquire_image(AImageReader *reader, AImage **image) {
    int fd = -1;
    int result;
    for (int elapsed = 0; elapsed < 5000; elapsed++) {
        result = AImageReader_acquireNextImageAsync(reader, image, &fd);
        if (result != AMEDIA_IMGREADER_NO_BUFFER_AVAILABLE) break;
        usleep(1000);
    }
    if (result != AMEDIA_OK) return result;
    if (fd < 0) return AMEDIA_OK;
    struct pollfd fence = { .fd = fd, .events = POLLIN };
    do { result = poll(&fence, 1, 5000); } while (result < 0 && errno == EINTR);
    close(fd);
    if (result > 0 && (fence.revents & POLLIN) && !(fence.revents & (POLLERR | POLLHUP))) return AMEDIA_OK;
    AImage_delete(*image);
    *image = NULL;
    return AMEDIA_ERROR_UNKNOWN;
}

#define VK_CHECK(call) do { result = (call); if (result != VK_SUCCESS) goto failed; } while (0)

static VkResult create_converter(VkDevice device,
    const VkAndroidHardwareBufferFormatPropertiesANDROID *properties, VkFormat target,
    VkSamplerYcbcrModelConversion model, VkSamplerYcbcrRange range, Converter **out) {
    Converter *c = calloc(1, sizeof(*c));
    if (!c) return VK_ERROR_OUT_OF_HOST_MEMORY;
    atomic_init(&c->references, 1);
    c->device = device;
    c->target = target;
    c->external_format = properties->externalFormat;
    c->format = c->external_format ? VK_FORMAT_UNDEFINED : properties->format;
    c->model = model;
    c->range = range;
    VkResult result;
    VkShaderModule vertex = VK_NULL_HANDLE, fragment = VK_NULL_HANDLE;
    VkExternalFormatANDROID external = {
        .sType = VK_STRUCTURE_TYPE_EXTERNAL_FORMAT_ANDROID, .externalFormat = c->external_format,
    };
    VkSamplerYcbcrConversionCreateInfo conversion = {
        .sType = VK_STRUCTURE_TYPE_SAMPLER_YCBCR_CONVERSION_CREATE_INFO,
        .pNext = c->external_format ? &external : NULL, .format = c->format,
        .ycbcrModel = model, .ycbcrRange = range, .components = properties->samplerYcbcrConversionComponents,
        .xChromaOffset = properties->suggestedXChromaOffset, .yChromaOffset = properties->suggestedYChromaOffset,
        .chromaFilter = VK_FILTER_NEAREST,
    };
    PFN_vkCreateSamplerYcbcrConversion create_conversion =
        (PFN_vkCreateSamplerYcbcrConversion)vkGetDeviceProcAddr(device, "vkCreateSamplerYcbcrConversion");
    c->destroy_conversion =
        (PFN_vkDestroySamplerYcbcrConversion)vkGetDeviceProcAddr(device, "vkDestroySamplerYcbcrConversion");
    if (!create_conversion || !c->destroy_conversion) {
        result = VK_ERROR_EXTENSION_NOT_PRESENT;
        goto failed;
    }
    VK_CHECK(create_conversion(device, &conversion, NULL, &c->conversion));
    VkSamplerYcbcrConversionInfo conversion_info = {
        .sType = VK_STRUCTURE_TYPE_SAMPLER_YCBCR_CONVERSION_INFO, .conversion = c->conversion,
    };
    VkSamplerCreateInfo sampler = {
        .sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO, .pNext = &conversion_info,
        .magFilter = VK_FILTER_NEAREST, .minFilter = VK_FILTER_NEAREST,
        .addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, .addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
        .addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
    };
    VK_CHECK(vkCreateSampler(device, &sampler, NULL, &c->sampler));
    VkDescriptorSetLayoutBinding binding = {
        .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, .descriptorCount = 1,
        .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT, .pImmutableSamplers = &c->sampler,
    };
    VkDescriptorSetLayoutCreateInfo layout = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, .bindingCount = 1, .pBindings = &binding,
    };
    VK_CHECK(vkCreateDescriptorSetLayout(device, &layout, NULL, &c->set_layout));
    VkPushConstantRange crop_range = { .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT, .size = 4 * sizeof(float) };
    VkPipelineLayoutCreateInfo pipeline_layout = {
        .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, .setLayoutCount = 1, .pSetLayouts = &c->set_layout,
        .pushConstantRangeCount = 1, .pPushConstantRanges = &crop_range,
    };
    VK_CHECK(vkCreatePipelineLayout(device, &pipeline_layout, NULL, &c->pipeline_layout));
    VkAttachmentDescription attachment = {
        .format = target, .samples = VK_SAMPLE_COUNT_1_BIT, .loadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE,
        .storeOp = VK_ATTACHMENT_STORE_OP_STORE, .initialLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
        .finalLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
    };
    VkAttachmentReference reference = { .layout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL };
    VkSubpassDescription subpass = { .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS,
        .colorAttachmentCount = 1, .pColorAttachments = &reference };
    VkRenderPassCreateInfo pass = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
        .attachmentCount = 1, .pAttachments = &attachment, .subpassCount = 1, .pSubpasses = &subpass };
    VK_CHECK(vkCreateRenderPass(device, &pass, NULL, &c->pass));

    VkShaderModuleCreateInfo shader = { .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        .codeSize = sizeof(video_vertex), .pCode = video_vertex };
    VK_CHECK(vkCreateShaderModule(device, &shader, NULL, &vertex));
    shader.codeSize = sizeof(video_fragment);
    shader.pCode = video_fragment;
    VK_CHECK(vkCreateShaderModule(device, &shader, NULL, &fragment));
    VkPipelineShaderStageCreateInfo stages[] = {
        { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = vertex, .pName = "main" },
        { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = fragment, .pName = "main" },
    };
    VkPipelineVertexInputStateCreateInfo vertices = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO };
    VkPipelineInputAssemblyStateCreateInfo geometry = { .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
        .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST };
    VkPipelineViewportStateCreateInfo viewport = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
        .viewportCount = 1, .scissorCount = 1 };
    VkPipelineRasterizationStateCreateInfo raster = { .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
        .lineWidth = 1.0 };
    VkPipelineMultisampleStateCreateInfo ms = { .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
        .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT };
    VkPipelineColorBlendAttachmentState rgba = { .colorWriteMask = 0xf };
    VkPipelineColorBlendStateCreateInfo blend = { .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
        .attachmentCount = 1, .pAttachments = &rgba };
    const VkDynamicState states[] = { VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR };
    VkPipelineDynamicStateCreateInfo dynamic = { .sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
        .dynamicStateCount = 2, .pDynamicStates = states };
    VkGraphicsPipelineCreateInfo pipeline = { .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
        .stageCount = 2, .pStages = stages, .pVertexInputState = &vertices, .pInputAssemblyState = &geometry,
        .pViewportState = &viewport, .pRasterizationState = &raster, .pMultisampleState = &ms,
        .pColorBlendState = &blend, .pDynamicState = &dynamic, .layout = c->pipeline_layout, .renderPass = c->pass };
    VK_CHECK(vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &pipeline, NULL, &c->pipeline));
    vkDestroyShaderModule(device, fragment, NULL);
    vkDestroyShaderModule(device, vertex, NULL);
    *out = c;
    return VK_SUCCESS;
failed:
    vkDestroyShaderModule(device, fragment, NULL);
    vkDestroyShaderModule(device, vertex, NULL);
    oq_video_release_converter(c);
    return result;
}

VkResult oq_video_record(AImage *source, VkDevice device, VkCommandBuffer commands,
    uint32_t queue_family, VkImage target_image, VkImageView target, uint32_t width, uint32_t height,
    VkFormat target_format, int standard, int full, Converter **converter, FrameResources **retained) {
    AHardwareBuffer *buffer = NULL;
    if (AImage_getHardwareBuffer(source, &buffer) != AMEDIA_OK || !buffer) return VK_ERROR_INVALID_EXTERNAL_HANDLE;
    PFN_vkGetAndroidHardwareBufferPropertiesANDROID get_properties =
        (PFN_vkGetAndroidHardwareBufferPropertiesANDROID)vkGetDeviceProcAddr(device, "vkGetAndroidHardwareBufferPropertiesANDROID");
    if (!get_properties) return VK_ERROR_EXTENSION_NOT_PRESENT;
    VkAndroidHardwareBufferFormatPropertiesANDROID format = {
        .sType = VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_FORMAT_PROPERTIES_ANDROID,
    };
    VkAndroidHardwareBufferPropertiesANDROID properties = {
        .sType = VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID, .pNext = &format,
    };
    FrameResources *frame = calloc(1, sizeof(*frame));
    if (!frame) return VK_ERROR_OUT_OF_HOST_MEMORY;
    frame->device = device;
    VkResult result;
    VK_CHECK(get_properties(device, buffer, &properties));
    VkSamplerYcbcrModelConversion model = standard == 1 ? VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_709
        : standard == 6 ? VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_2020 : VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_601;
    VkSamplerYcbcrRange range = full ? VK_SAMPLER_YCBCR_RANGE_ITU_FULL : VK_SAMPLER_YCBCR_RANGE_ITU_NARROW;
    VkFormat image_format = format.externalFormat ? VK_FORMAT_UNDEFINED : format.format;
    Converter *c = *converter;
    if (!c || c->external_format != format.externalFormat || c->format != image_format
        || c->model != model || c->range != range || c->target != target_format) {
        VK_CHECK(create_converter(device, &format, target_format, model, range, &c));
        oq_video_release_converter(*converter);
        *converter = c;
    }

    AHardwareBuffer_Desc extent;
    AHardwareBuffer_describe(buffer, &extent);
    AImageCropRect visible;
    if (AImage_getCropRect(source, &visible) != AMEDIA_OK || visible.left < 0 || visible.top < 0
        || (uint64_t)visible.left + width > extent.width || (uint64_t)visible.top + height > extent.height
        || extent.layers != 1) {
        result = VK_ERROR_FORMAT_NOT_SUPPORTED;
        goto failed;
    }
    // Decoder allocations can be padded to the hardware macroblock extent.
    const float crop[] = {
        (float)width / extent.width, (float)height / extent.height,
        (float)visible.left / extent.width, (float)visible.top / extent.height,
    };
    VkExternalFormatANDROID external = {
        .sType = VK_STRUCTURE_TYPE_EXTERNAL_FORMAT_ANDROID, .externalFormat = format.externalFormat,
    };
    VkExternalMemoryImageCreateInfo external_memory = { .sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO,
        .pNext = format.externalFormat ? &external : NULL,
        .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID };
    VkImageCreateInfo image = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .pNext = &external_memory,
        .imageType = VK_IMAGE_TYPE_2D, .format = image_format, .extent = { extent.width, extent.height, 1 },
        .mipLevels = 1, .arrayLayers = 1, .samples = VK_SAMPLE_COUNT_1_BIT,
        .tiling = VK_IMAGE_TILING_OPTIMAL, .usage = VK_IMAGE_USAGE_SAMPLED_BIT };
    VK_CHECK(vkCreateImage(device, &image, NULL, &frame->image));
    VkImportAndroidHardwareBufferInfoANDROID import = { .sType = VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
        .buffer = buffer };
    VkMemoryDedicatedAllocateInfo dedicated = { .sType = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO,
        .pNext = &import, .image = frame->image };
    if (!properties.memoryTypeBits) {
        result = VK_ERROR_INVALID_EXTERNAL_HANDLE;
        goto failed;
    }
    VkMemoryAllocateInfo memory = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .pNext = &dedicated,
        .allocationSize = properties.allocationSize, .memoryTypeIndex = __builtin_ctz(properties.memoryTypeBits) };
    VK_CHECK(vkAllocateMemory(device, &memory, NULL, &frame->memory));
    VK_CHECK(vkBindImageMemory(device, frame->image, frame->memory, 0));
    VkSamplerYcbcrConversionInfo conversion = { .sType = VK_STRUCTURE_TYPE_SAMPLER_YCBCR_CONVERSION_INFO,
        .conversion = c->conversion };
    VkImageViewCreateInfo view = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .pNext = &conversion,
        .image = frame->image, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = image_format, .subresourceRange = color_range };
    VK_CHECK(vkCreateImageView(device, &view, NULL, &frame->view));
    VkDescriptorPoolSize size = { .type = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, .descriptorCount = 4 };
    VkDescriptorPoolCreateInfo pool = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, .maxSets = 1,
        .poolSizeCount = 1, .pPoolSizes = &size };
    VK_CHECK(vkCreateDescriptorPool(device, &pool, NULL, &frame->descriptor_pool));
    VkDescriptorSetAllocateInfo allocation = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
        .descriptorPool = frame->descriptor_pool, .descriptorSetCount = 1, .pSetLayouts = &c->set_layout };
    VkDescriptorSet set;
    VK_CHECK(vkAllocateDescriptorSets(device, &allocation, &set));
    VkDescriptorImageInfo sampled = { .imageView = frame->view, .imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL };
    VkWriteDescriptorSet write = { .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = set,
        .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, .pImageInfo = &sampled };
    vkUpdateDescriptorSets(device, 1, &write, 0, NULL);
    VkFramebufferCreateInfo framebuffer = { .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
        .renderPass = c->pass, .attachmentCount = 1, .pAttachments = &target, .width = width, .height = height, .layers = 1 };
    VK_CHECK(vkCreateFramebuffer(device, &framebuffer, NULL, &frame->framebuffer));
    frame->converter = c;
    atomic_fetch_add(&c->references, 1);

    VkImageMemoryBarrier acquire = { .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        .dstAccessMask = VK_ACCESS_SHADER_READ_BIT, .oldLayout = VK_IMAGE_LAYOUT_GENERAL,
        .newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, .srcQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT,
        .dstQueueFamilyIndex = queue_family, .image = frame->image, .subresourceRange = color_range };
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
        0, 0, NULL, 0, NULL, 1, &acquire);
    // The wgpu tracker keeps the output in RESOURCE across this native pass.
    // Restore its sampling layout before returning the image to the graph.
    VkImageMemoryBarrier target_layout = { .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        .srcAccessMask = VK_ACCESS_SHADER_READ_BIT, .dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
        .oldLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, .newLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .image = target_image, .subresourceRange = color_range };
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
        0, 0, NULL, 0, NULL, 1, &target_layout);
    VkRect2D area = { .extent = { width, height } };
    VkRenderPassBeginInfo render = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, .renderPass = c->pass,
        .framebuffer = frame->framebuffer, .renderArea = area };
    vkCmdBeginRenderPass(commands, &render, VK_SUBPASS_CONTENTS_INLINE);
    VkViewport viewport = { .width = width, .height = height, .maxDepth = 1.0 };
    vkCmdSetViewport(commands, 0, 1, &viewport);
    vkCmdSetScissor(commands, 0, 1, &area);
    vkCmdBindPipeline(commands, VK_PIPELINE_BIND_POINT_GRAPHICS, c->pipeline);
    vkCmdBindDescriptorSets(commands, VK_PIPELINE_BIND_POINT_GRAPHICS, c->pipeline_layout, 0, 1, &set, 0, NULL);
    vkCmdPushConstants(commands, c->pipeline_layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(crop), crop);
    vkCmdDraw(commands, 3, 1, 0, 0);
    vkCmdEndRenderPass(commands);
    target_layout.srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    target_layout.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
    target_layout.oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    target_layout.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT,
        0, 0, NULL, 0, NULL, 1, &target_layout);
    VkImageMemoryBarrier release = acquire;
    release.srcAccessMask = VK_ACCESS_SHADER_READ_BIT;
    release.dstAccessMask = 0;
    release.oldLayout = acquire.newLayout;
    release.newLayout = acquire.oldLayout;
    release.srcQueueFamilyIndex = queue_family;
    release.dstQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT;
    vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
        0, 0, NULL, 0, NULL, 1, &release);
    *retained = frame;
    return VK_SUCCESS;
failed:
    oq_video_release_frame(frame);
    return result;
}

/* Skia and wgpu both submit to the shared VkQueue. Skia uses the raw loader
 * entry points, outside wgpu's queue lock. Serialize them at the dispatch boundary. */
static pthread_mutex_t queue_lock = PTHREAD_MUTEX_INITIALIZER;
static _Atomic(PFN_vkQueueSubmit2) submit2;
static _Atomic(PFN_vkQueueSubmit2KHR) submit2_khr;

#define SERIALIZE(call) \
    pthread_mutex_lock(&queue_lock); \
    VkResult output = (call); \
    pthread_mutex_unlock(&queue_lock); \
    return output

static VKAPI_ATTR VkResult VKAPI_CALL queue_submit(VkQueue queue, uint32_t count, const VkSubmitInfo *info, VkFence fence) {
    SERIALIZE(vkQueueSubmit(queue, count, info, fence));
}
static VKAPI_ATTR VkResult VKAPI_CALL queue_submit2(VkQueue queue, uint32_t count, const VkSubmitInfo2 *info, VkFence fence) {
    SERIALIZE(atomic_load(&submit2)(queue, count, info, fence));
}
static VKAPI_ATTR VkResult VKAPI_CALL queue_submit2_khr(VkQueue queue, uint32_t count, const VkSubmitInfo2 *info, VkFence fence) {
    SERIALIZE(atomic_load(&submit2_khr)(queue, count, info, fence));
}
static VKAPI_ATTR VkResult VKAPI_CALL queue_present(VkQueue queue, const VkPresentInfoKHR *info) {
    SERIALIZE(vkQueuePresentKHR(queue, info));
}
static VKAPI_ATTR VkResult VKAPI_CALL queue_wait_idle(VkQueue queue) {
    SERIALIZE(vkQueueWaitIdle(queue));
}
static VKAPI_ATTR VkResult VKAPI_CALL device_wait_idle(VkDevice device) {
    SERIALIZE(vkDeviceWaitIdle(device));
}

static PFN_vkVoidFunction queue_proc(const char *name, PFN_vkVoidFunction original) {
    if (!original) return NULL;
    if (strcmp(name, "vkQueueSubmit") == 0) return (PFN_vkVoidFunction)queue_submit;
    if (strcmp(name, "vkQueueSubmit2") == 0) {
        atomic_store(&submit2, (PFN_vkQueueSubmit2)original);
        return (PFN_vkVoidFunction)queue_submit2;
    }
    if (strcmp(name, "vkQueueSubmit2KHR") == 0) {
        atomic_store(&submit2_khr, (PFN_vkQueueSubmit2KHR)original);
        return (PFN_vkVoidFunction)queue_submit2_khr;
    }
    if (strcmp(name, "vkQueuePresentKHR") == 0) return (PFN_vkVoidFunction)queue_present;
    if (strcmp(name, "vkQueueWaitIdle") == 0) return (PFN_vkVoidFunction)queue_wait_idle;
    if (strcmp(name, "vkDeviceWaitIdle") == 0) return (PFN_vkVoidFunction)device_wait_idle;
    return original;
}

static VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL device_proc(VkDevice device, const char *name) {
    return queue_proc(name, vkGetDeviceProcAddr(device, name));
}

VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL oq_video_get_instance_proc(VkInstance instance, const char *name) {
    if (instance && strcmp(name, "vkGetDeviceProcAddr") == 0) return (PFN_vkVoidFunction)device_proc;
    return queue_proc(name, vkGetInstanceProcAddr(instance, name));
}
