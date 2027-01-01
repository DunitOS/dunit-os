/* Distinguish testing a loader without a driver from testing a Vulkan device. */
#include <vulkan/vulkan.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>

int render_triangle(VkPhysicalDevice, VkDevice, VkQueue, VkCommandPool, VkBuffer, VkDeviceMemory);

/* One transfer queue, bounded fence, coherent memory and complete readback.
 * This path requires an actual ICD. It never substitutes a CPU memcpy. */
static int transfer(VkPhysicalDevice gpu, int render) {
    VkQueueFamilyProperties families[32];
    uint32_t count = 32, family = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(gpu, &count, families);
    VkQueueFlags allowed = render ? VK_QUEUE_GRAPHICS_BIT :
        (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT);
    while (family < count && !(families[family].queueFlags & allowed)) family++;
    if (family == count) return 4;
    VkPhysicalDeviceProperties props;
    vkGetPhysicalDeviceProperties(gpu, &props);
    printf("[VK] device=%s\n", props.deviceName);
    float priority = 1;
    VkDeviceQueueCreateInfo qci = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
        .queueFamilyIndex = family, .queueCount = 1, .pQueuePriorities = &priority
    };
    VkDeviceCreateInfo dci = {
        .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
        .queueCreateInfoCount = 1, .pQueueCreateInfos = &qci
    };
    VkDevice device;
    if (vkCreateDevice(gpu, &dci, NULL, &device) != VK_SUCCESS) return 5;
    VkQueue queue;
    vkGetDeviceQueue(device, family, 0, &queue);
    VkDeviceMemory memory = VK_NULL_HANDLE;
    VkBuffer buffer = VK_NULL_HANDLE;
    VkCommandPool pool = VK_NULL_HANDLE;
    VkFence fence = VK_NULL_HANDLE;
    void *mapped = NULL;
    int status = 6;
    enum { BYTES = 4096 };
    VkBufferCreateInfo bci = {
        .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = BYTES,
        .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT, .sharingMode = VK_SHARING_MODE_EXCLUSIVE
    };
    if (vkCreateBuffer(device, &bci, NULL, &buffer) != VK_SUCCESS) goto done;
    VkMemoryRequirements req;
    VkPhysicalDeviceMemoryProperties types;
    vkGetBufferMemoryRequirements(device, buffer, &req);
    vkGetPhysicalDeviceMemoryProperties(gpu, &types);
    VkMemoryPropertyFlags flags = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
    uint32_t index = 0;
    for (; index < types.memoryTypeCount; ++index) {
        if ((req.memoryTypeBits & (1u << index)) &&
            (types.memoryTypes[index].propertyFlags & flags) == flags) break;
    }
    if (index == types.memoryTypeCount) goto done;
    VkMemoryAllocateInfo alloc = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .allocationSize = req.size, .memoryTypeIndex = index
    };
    if (vkAllocateMemory(device, &alloc, NULL, &memory) != VK_SUCCESS ||
        vkBindBufferMemory(device, buffer, memory, 0) != VK_SUCCESS) goto done;
    VkCommandPoolCreateInfo pci = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .queueFamilyIndex = family
    };
    if (vkCreateCommandPool(device, &pci, NULL, &pool) != VK_SUCCESS) goto done;
    VkCommandBufferAllocateInfo aci = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
        .commandPool = pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1
    };
    VkCommandBuffer cmd;
    VkCommandBufferBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO };
    if (vkAllocateCommandBuffers(device, &aci, &cmd) != VK_SUCCESS ||
        vkBeginCommandBuffer(cmd, &begin) != VK_SUCCESS) goto done;
    const uint32_t pattern = 0xd0123456;
    vkCmdFillBuffer(cmd, buffer, 0, BYTES, pattern);
    VkMemoryBarrier barrier = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
        .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_HOST_READ_BIT
    };
    vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
                         0, 1, &barrier, 0, NULL, 0, NULL);
    VkFenceCreateInfo fci = { .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
    VkSubmitInfo submit = {
        .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cmd
    };
    if (vkEndCommandBuffer(cmd) != VK_SUCCESS ||
        vkCreateFence(device, &fci, NULL, &fence) != VK_SUCCESS ||
        vkQueueSubmit(queue, 1, &submit, fence) != VK_SUCCESS) goto done;
    VkResult waited = vkWaitForFences(device, 1, &fence, VK_TRUE, 5000000000ULL);
    if (waited != VK_SUCCESS) {
        /* Do not release potentially in-flight resources on a stuck queue. */
        fprintf(stderr, "[VK] fence failure %d\n", waited);
        _Exit(7);
    }
    if (vkMapMemory(device, memory, 0, BYTES, 0, &mapped) != VK_SUCCESS) goto done;
    status = 0;
    for (size_t i = 0; i < BYTES / sizeof(uint32_t); ++i) {
        if (((uint32_t *)mapped)[i] != pattern) { status = 8; break; }
    }
    vkUnmapMemory(device, memory);
    if (!status) puts("[VK] submit, fence and 4096-byte readback PASS");
    if (!status && render) status = render_triangle(gpu, device, queue, pool, buffer, memory);
done:
    vkDestroyFence(device, fence, NULL);
    vkDestroyCommandPool(device, pool, NULL);
    vkDestroyBuffer(device, buffer, NULL);
    vkFreeMemory(device, memory, NULL);
    vkDestroyDevice(device, NULL);
    return status;
}


int main(int argc, char **argv) {
    int empty = argc == 2 && !strcmp(argv[1], "--expect-no-icd");
    int render = argc == 2 && !strcmp(argv[1], "--render");
    if (argc != 1 && !empty && !render) return 12;
    uint32_t version = 0, count = 0;
    if (vkEnumerateInstanceVersion(&version) != VK_SUCCESS || version < VK_API_VERSION_1_0 ||
        !vkGetInstanceProcAddr(NULL, "vkCreateInstance") ||
        vkGetInstanceProcAddr(NULL, "vkDunitInvalidEntryPoint")) return 1;
    printf("[VK] loader=%u.%u.%u\n", VK_API_VERSION_MAJOR(version),
           VK_API_VERSION_MINOR(version), VK_API_VERSION_PATCH(version));
    VkInstanceCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO };
    VkInstance instance = VK_NULL_HANDLE;
    VkResult result = vkCreateInstance(&ci, NULL, &instance);
    if (empty && result == VK_ERROR_INCOMPATIBLE_DRIVER) {
        puts("[VK] loader correctly rejected absent ICD");
        return 0;
    }
    if (result != VK_SUCCESS) {
        printf("[VK] vkCreateInstance returned %d\n", result);
        return 2;
    }
    VkPhysicalDevice first;
    count = 1;
    result = vkEnumeratePhysicalDevices(instance, &count, &first);
    int status = 3;
    if (!empty && (result == VK_SUCCESS || result == VK_INCOMPLETE) && count == 1)
        status = transfer(first, render);
    vkDestroyInstance(instance, NULL);
    return status;
}
