// The game's renderer (player/src/gfx.rs) on Vulkan 1.0, within what vulkan4xenon has.
//
// Everything goes into one command buffer in the order the game asks, uploads between passes, so a texture drawn into,
// written and drawn again comes out right. The console's GPU memory comes in 64 KB pages, so shapes share one buffer
// and small textures share blocks. The screen's pass is multisampled; passes into textures aren't.
#include <stdio.h>
#include <stdlib.h>
#include <vulkan/vulkan.h>

#include "host.h"
#include "shaders.h"

#define CHECK(call) do { VkResult r_ = (call); if (r_ < 0) host_fail("%s: %d (%s:%d)", #call, (int)r_, __FILE__, __LINE__); } while (0)

enum { SLOTS = 2, WIDTH = 1280, HEIGHT = 720, VERTEX_BYTES = 12, PUSH_WORDS = 24 };
// The console's largest texture, and the largest that can be drawn into.
enum { MAX_SIDE = 8192, MAX_TARGET_SIDE = 4096 };
enum { MAX_TEXTURES = 4096, MAX_MESHES = 16384, MAX_BLOCKS = 32, MAX_TRASH = 16384, MAX_HOLES = 4096 };
enum { STAGING_BYTES = 6 << 20, GEOMETRY_BYTES = 24 << 20, BLOCK_BYTES = 4 << 20 };
#define FORMAT VK_FORMAT_R8G8B8A8_UNORM
#define SCREEN_FORMAT VK_FORMAT_B8G8R8A8_UNORM
enum { OP_BEGIN = 1, OP_END, OP_DRAW, OP_SCISSOR };
enum { BEGIN_CLEAR = 1, BEGIN_STENCIL = 2 };
enum { SHADERS = 4, BLENDS = 9, MASKS = 4, SAMPLERS = 4 };

// Ranges handed out of a block: the holes left, in order.
typedef struct { uint32_t at, size; } Hole;
typedef struct { Hole *holes; uint32_t count; } Heap;
static void heap_make(Heap *h, uint32_t size) {
	h->holes = malloc(MAX_HOLES * sizeof(Hole));
	if (!h->holes) host_fail("no memory for a heap");
	h->holes[0] = (Hole){0, size};
	h->count = 1;
}
static uint32_t heap_take(Heap *h, uint32_t size, uint32_t align) {
	for (uint32_t i = 0; i < h->count; i++) {
		Hole *o = &h->holes[i];
		uint32_t at_byte = (o->at + align - 1) & ~(align - 1), skip = at_byte - o->at;
		if (o->size < skip + size) continue;
		uint32_t after = o->size - skip - size;
		if (skip && after && h->count == MAX_HOLES) continue;
		if (skip && after) {
			memmove(o + 2, o + 1, (h->count - i - 1) * sizeof *o);
			o[1] = (Hole){at_byte + size, after};
			o->size = skip;
			h->count++;
		} else if (skip) {
			o->size = skip;
		} else if (after) {
			*o = (Hole){at_byte + size, after};
		} else {
			memmove(o, o + 1, (h->count - i - 1) * sizeof *o);
			h->count--;
		}
		return at_byte;
	}
	return UINT32_MAX;
}
static void heap_give(Heap *h, uint32_t at_byte, uint32_t size) {
	uint32_t i = 0;
	while (i < h->count && h->holes[i].at < at_byte) i++;
	Hole *o = &h->holes[i];
	bool before = i && o[-1].at + o[-1].size == at_byte, after = i < h->count && at_byte + size == o->at;
	if (before && after) {
		o[-1].size += size + o->size;
		memmove(o, o + 1, (h->count - i - 1) * sizeof *o);
		h->count--;
	} else if (before) {
		o[-1].size += size;
	} else if (after) {
		*o = (Hole){at_byte, o->size + size};
	} else if (h->count < MAX_HOLES) { // else the range is lost, which only a very broken-up heap does
		memmove(o + 1, o, (h->count - i) * sizeof *o);
		*o = (Hole){at_byte, size};
		h->count++;
	}
}

typedef struct {
	uint32_t w, h, block, offset, bytes; // block: MAX_BLOCKS for memory of its own
	uint32_t whole_w, whole_h; // as the game knows it: large ones are stored smaller when memory is short
	uint32_t takes;
	VkImage image;
	VkDeviceMemory memory;
	VkImageView view;
	VkFramebuffer framebuffers[2]; // without and with a stencil
	VkImage depth;
	VkDeviceMemory depth_memory;
	VkImageView depth_view;
	uint32_t shared_depth; // one more than its place in depths, or 0
	VkDescriptorSet sets[SAMPLERS];
	bool used, filled;
} Texture;
typedef struct { uint32_t vertices, indices, bytes; bool used; } Mesh;
typedef struct { uint32_t after; bool is_mesh; union { Mesh mesh; Texture texture; }; } Trash;

static Texture *textures;
static Mesh *meshes;
static Trash *trash;
static uint32_t trash_count;
static struct { VkDeviceMemory memory; Heap heap; } blocks[MAX_BLOCKS];
static uint32_t block_types;
static Heap geometry;
static uint32_t geometry_used; // bytes of it taken

static VkPhysicalDevice physical;
static VkDevice device;
static VkQueue queue;
static VkSwapchainKHR swapchain;
static VkImage screens[5], many_image, many_depth;
static VkImageView screen_views[5], many_view, many_depth_view;
static VkDeviceMemory many_memory, many_depth_memory;
static VkFramebuffer screen_framebuffers[5];
static uint32_t screen_count, screen, samples = 4;
static bool screen_acquired;
static VkFormat depth_format = VK_FORMAT_D24_UNORM_S8_UINT;
static VkDescriptorSetLayout set_layout;
static VkDescriptorPool pool;
static VkPipelineLayout pipeline_layout;
static VkSampler samplers[SAMPLERS];
static VkShaderModule vertex_module, fragment_modules[SHADERS];
static VkRenderPass screen_pass, texture_passes[2][2]; // clears, has a stencil
static VkPipeline pipelines[3][SHADERS][BLENDS][MASKS]; // for the screen, a texture, a texture with a stencil

static VkBuffer geometry_buffer, staging_buffer, readback_buffer;
static uint8_t *geometry_map, *staging_map, *readback_map;
static VkDeviceMemory readback_memory;
static uint32_t readback_bytes;
static uint32_t frame; // submits so far
static uint32_t draws, shown;
uint32_t gpu_frames(void) { return *(volatile uint32_t *)&shown; }
static struct {
	VkCommandPool pool;
	VkCommandBuffer commands;
	VkFence fence;
	VkSemaphore acquired, rendered;
	bool pending, recording;
	uint32_t staging_used;
} slots[SLOTS];
#define SLOT (&slots[frame % SLOTS])

static VkDeviceMemory allocate(VkMemoryRequirements need, VkMemoryPropertyFlags want, bool last_first) {
	VkPhysicalDeviceMemoryProperties have;
	vkGetPhysicalDeviceMemoryProperties(physical, &have);
	for (int pass = 0; pass < 2; pass++, want &= ~VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)
		for (uint32_t k = 0; k < have.memoryTypeCount; k++) {
			uint32_t i = last_first ? have.memoryTypeCount - 1 - k : k;
			if (!(need.memoryTypeBits >> i & 1) || (have.memoryTypes[i].propertyFlags & want) != want) continue;
			VkMemoryAllocateInfo info = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, NULL, need.size, i};
			VkDeviceMemory memory;
			// Where there's a swap, it keeps some memory free for the console beside what this takes.
			platform_make_room((uint32_t)need.size);
			if (!vkAllocateMemory(device, &info, NULL, &memory)) return memory;
			// Short: some of the game's memory goes to the swap file, where there is one, and it's tried again.
			if (platform_make_room((uint32_t)need.size) && !vkAllocateMemory(device, &info, NULL, &memory)) return memory;
		}
	return VK_NULL_HANDLE;
}
static VkBuffer make_buffer(uint32_t size, VkBufferUsageFlags usage, uint8_t **map, VkDeviceMemory *keep, bool cached) {
	VkBufferCreateInfo info = {VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = size, .usage = usage};
	VkBuffer b;
	CHECK(vkCreateBuffer(device, &info, NULL, &b));
	VkMemoryRequirements need;
	vkGetBufferMemoryRequirements(device, b, &need);
	VkDeviceMemory m = allocate(need, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT, cached);
	if (!m) host_fail("no %u KB for a buffer", (unsigned)(size >> 10));
	CHECK(vkBindBufferMemory(device, b, m, 0));
	CHECK(vkMapMemory(device, m, 0, VK_WHOLE_SIZE, 0, (void **)map));
	if (keep) *keep = m;
	return b;
}
static VkImage new_image(uint32_t w, uint32_t h, uint32_t count, VkFormat format, VkImageUsageFlags usage) {
	VkImageCreateInfo info = {VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .imageType = VK_IMAGE_TYPE_2D, .format = format,
		.extent = {w, h, 1}, .mipLevels = 1, .arrayLayers = 1, .samples = (VkSampleCountFlagBits)count, .usage = usage};
	VkImage image;
	VkResult r = vkCreateImage(device, &info, NULL, &image);
	if (r) host_log("a %ux%u image, format %d: %d", (unsigned)w, (unsigned)h, (int)format, (int)r);
	return r ? VK_NULL_HANDLE : image;
}
static VkDeviceMemory back_image(VkImage image) {
	VkMemoryRequirements need;
	vkGetImageMemoryRequirements(device, image, &need);
	VkDeviceMemory m = allocate(need, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, false);
	if (m) CHECK(vkBindImageMemory(device, image, m, 0));
	return m;
}
static VkImageView make_view(VkImage image, VkFormat format, VkImageAspectFlags aspect) {
	VkImageViewCreateInfo info = {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = image, .viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = format, .subresourceRange = {aspect, 0, 1, 0, 1}};
	VkImageView view;
	CHECK(vkCreateImageView(device, &info, NULL, &view));
	return view;
}
static VkImage make_depth(uint32_t w, uint32_t h, uint32_t count, VkDeviceMemory *memory, VkImageView *view) {
	VkImage image = new_image(w, h, count, depth_format, VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT);
	if (!image || !(*memory = back_image(image))) host_fail("no memory for a %ux%u stencil", (unsigned)w, (unsigned)h);
	*view = make_view(image, depth_format, VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT);
	return image;
}

// Stencils are cleared as a pass begins and not kept after it, so textures of a size share one.
static struct { uint32_t w, h, users; VkImage image; VkDeviceMemory memory; VkImageView view; } depths[32];
static void drop_depth(uint32_t n) {
	vkDestroyImageView(device, depths[n].view, NULL);
	vkDestroyImage(device, depths[n].image, NULL);
	vkFreeMemory(device, depths[n].memory, NULL);
	memset(&depths[n], 0, sizeof depths[n]);
}
// Past this many pixels there's memory for one stencil only.
enum { LARGE_STENCIL = 2 << 20 };
static uint32_t large_used; // the frame that last drew with it
static void submit(bool wait);
static void begin(void);
static void empty_trash(bool all);
static void drop_large_depths(void) {
	for (uint32_t n = 0; n < 32; n++) {
		if (!depths[n].image || depths[n].w * depths[n].h <= LARGE_STENCIL) continue;
		submit(true);
		CHECK(vkDeviceWaitIdle(device));
		empty_trash(true);
		for (uint32_t k = 0; k < MAX_TEXTURES; k++) {
			Texture *t = &textures[k];
			if (!t->used || t->shared_depth != n + 1) continue;
			if (t->framebuffers[1]) vkDestroyFramebuffer(device, t->framebuffers[1], NULL);
			t->framebuffers[1] = VK_NULL_HANDLE, t->shared_depth = 0, t->depth_view = VK_NULL_HANDLE;
		}
		if (depths[n].image) drop_depth(n);
		begin();
	}
}
// False if there's no room to share one. May submit what's recorded so far.
static bool share_depth(Texture *t) {
	uint32_t place = 32;
	for (uint32_t n = 0; n < 32; n++) {
		if (depths[n].image && depths[n].w == t->w && depths[n].h == t->h) {
			depths[n].users++, t->shared_depth = n + 1, t->depth_view = depths[n].view;
			return true;
		}
		if (!depths[n].image && (place == 32 || depths[place].image)) place = n;
		else if (place == 32 && !depths[n].users) place = n;
	}
	if (t->w * t->h > LARGE_STENCIL) {
		drop_large_depths();
		host_log("a stencil of %ux%u", (unsigned)t->w, (unsigned)t->h);
		for (place = 0; place < 32 && depths[place].image && depths[place].users; place++) {}
	}
	if (place == 32) return false;
	if (depths[place].image) drop_depth(place);
	depths[place].image = make_depth(t->w, t->h, 1, &depths[place].memory, &depths[place].view);
	depths[place].w = t->w, depths[place].h = t->h, depths[place].users = 1;
	t->shared_depth = place + 1, t->depth_view = depths[place].view;
	return true;
}

static uint32_t texture_bytes;
uint32_t gpu_texture_mb(void) { return texture_bytes >> 20; }
static void free_texture(Texture *t) {
	texture_bytes -= t->takes;
	for (int i = 0; i < SAMPLERS; i++)
		if (t->sets[i]) CHECK(vkFreeDescriptorSets(device, pool, 1, &t->sets[i]));
	for (int i = 0; i < 2; i++)
		if (t->framebuffers[i]) vkDestroyFramebuffer(device, t->framebuffers[i], NULL);
	// Small ones stay for the next texture of their size.
	if (t->shared_depth && !--depths[t->shared_depth - 1].users && t->w * t->h > 65536) drop_depth(t->shared_depth - 1);
	if (t->depth) {
		vkDestroyImageView(device, t->depth_view, NULL);
		vkDestroyImage(device, t->depth, NULL);
		vkFreeMemory(device, t->depth_memory, NULL);
	}
	vkDestroyImageView(device, t->view, NULL);
	vkDestroyImage(device, t->image, NULL);
	if (t->block < MAX_BLOCKS) {
		Heap *h = &blocks[t->block].heap;
		heap_give(h, t->offset, t->bytes);
		// An empty block goes back to the console, for the game's memory or larger pictures: the trash it was in is done.
		if (h->count == 1 && h->holes[0].at == 0 && h->holes[0].size == BLOCK_BYTES) {
			vkFreeMemory(device, blocks[t->block].memory, NULL);
			free(h->holes);
			blocks[t->block].memory = VK_NULL_HANDLE;
			*h = (Heap){0};
		}
	} else {
		vkFreeMemory(device, t->memory, NULL);
	}
}
static void empty_trash(bool all) {
	uint32_t kept = 0;
	for (uint32_t i = 0; i < trash_count; i++) {
		Trash *t = &trash[i];
		if (!all && t->after > frame) {
			if (kept != i) trash[kept] = *t;
			kept++;
		} else if (t->is_mesh) {
			heap_give(&geometry, t->mesh.vertices, t->mesh.bytes), geometry_used -= t->mesh.bytes;
		} else {
			free_texture(&t->texture);
		}
	}
	trash_count = kept;
}

// Milliseconds since the last line in the log: waiting for the GPU, recording, and submitting.
static double waiting, recording, submitting, reading, writing;
static uint32_t reads, writes, read_pixels, written_pixels, slow_pixels;
static double now_ms(void) {
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (double)t.tv_sec * 1e3 + (double)t.tv_nsec / 1e6;
}
static void begin(void) {
	if (SLOT->recording) return;
	const double start = now_ms();
	if (SLOT->pending) {
		CHECK(vkWaitForFences(device, 1, &SLOT->fence, VK_TRUE, UINT64_MAX));
		CHECK(vkResetFences(device, 1, &SLOT->fence));
		SLOT->pending = false;
	}
	waiting += now_ms() - start;
	empty_trash(false);
	CHECK(vkResetCommandPool(device, SLOT->pool, 0));
	VkCommandBufferBeginInfo info = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, NULL, VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT, NULL};
	CHECK(vkBeginCommandBuffer(SLOT->commands, &info));
	SLOT->recording = true;
	SLOT->staging_used = 0;
}
static void submit(bool wait) {
	begin();
	const double start = now_ms();
	CHECK(vkEndCommandBuffer(SLOT->commands));
	VkPipelineStageFlags stage = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
	bool show = screen_acquired && !wait;
	VkSubmitInfo info = {VK_STRUCTURE_TYPE_SUBMIT_INFO, .waitSemaphoreCount = show, .pWaitSemaphores = &SLOT->acquired,
		.pWaitDstStageMask = &stage, .commandBufferCount = 1, .pCommandBuffers = &SLOT->commands, .signalSemaphoreCount = show,
		.pSignalSemaphores = &SLOT->rendered};
	CHECK(vkQueueSubmit(queue, 1, &info, SLOT->fence));
	if (show) {
		VkPresentInfoKHR present = {VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, NULL, 1, &SLOT->rendered, 1, &swapchain, &screen, NULL};
		CHECK(vkQueuePresentKHR(queue, &present));
		screen_acquired = false;
	}
	SLOT->pending = true;
	SLOT->recording = false;
	submitting += now_ms() - start;
	if (wait) CHECK(vkWaitForFences(device, 1, &SLOT->fence, VK_TRUE, UINT64_MAX));
	frame++;
}
static void discard(Trash t) {
	if (trash_count == MAX_TRASH) {
		submit(true);
		CHECK(vkDeviceWaitIdle(device));
		empty_trash(true);
	}
	t.after = frame + SLOTS;
	trash[trash_count++] = t;
}
static void barrier(VkImage image, VkImageLayout from, VkImageLayout to) {
	VkImageMemoryBarrier b = {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, NULL, VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT,
		VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT, from, to, VK_QUEUE_FAMILY_IGNORED, VK_QUEUE_FAMILY_IGNORED, image,
		{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}};
	vkCmdPipelineBarrier(SLOT->commands, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0, NULL, 0, NULL, 1, &b);
}

static Texture *texture_at(uint32_t id) { return id && id <= MAX_TEXTURES && textures[id - 1].used ? &textures[id - 1] : NULL; }

// 0 if there's no room for it.
// Eighths of its width and height that a large picture is stored at, for others to fit as well.
static uint32_t eighths(uint32_t w, uint32_t h) {
	const uint32_t takes = w * h >> 18;
	if (w * h <= 2u << 20 || w > MAX_SIDE || h > MAX_SIDE) return 8;
	uint32_t left = platform_free_mb(texture_bytes >> 20);
	if (left < takes + 90 && trash_count) {
		// What has been let go may make the difference.
		submit(true);
		CHECK(vkDeviceWaitIdle(device));
		empty_trash(true);
		left = platform_free_mb(texture_bytes >> 20);
	}
	left = left > takes ? left - takes : 0;
	const uint32_t n = left >= 90 ? 8 : left >= 55 ? 6 : left >= 30 ? 4 : 2;
	host_log("a picture of %ux%u, stored at %u/8; %u MB would be left", (unsigned)w, (unsigned)h, (unsigned)n, (unsigned)left);
	return n;
}
U32 import_texture_create(wasmModuleInstance *i, U32 w, U32 h) {
	(void)i;
	static uint32_t next;
	uint32_t tries = 0;
	while (tries < MAX_TEXTURES && textures[next].used) next = (next + 1) % MAX_TEXTURES, tries++;
	if (tries == MAX_TEXTURES || !w || !h || w > MAX_SIDE || h > MAX_SIDE) {
		host_log("no texture of %ux%u", (unsigned)w, (unsigned)h);
		return 0;
	}
	const uint32_t whole_w = w, whole_h = h, n = eighths(w, h);
	w = (w * n + 7) / 8, h = (h * n + 7) / 8;
	bool target = w <= MAX_TARGET_SIDE && h <= MAX_TARGET_SIDE;
	Texture t = {.w = w, .h = h, .whole_w = whole_w, .whole_h = whole_h, .used = true, .block = MAX_BLOCKS};
	t.image = new_image(w, h, 1, FORMAT, VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT
		| (target ? VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT : 0));
	if (!t.image) return 0;
	VkMemoryRequirements need;
	vkGetImageMemoryRequirements(device, t.image, &need);
	if (need.size <= BLOCK_BYTES / 4) {
		// The blocks there are first, then a new one: a block given back stays so while the others have room.
		for (int fresh = 0; fresh < 2 && t.block == MAX_BLOCKS; fresh++)
			for (uint32_t b = 0; b < MAX_BLOCKS && t.block == MAX_BLOCKS; b++) {
				if (!blocks[b].memory) {
					if (!fresh) continue;
					VkMemoryRequirements whole = {BLOCK_BYTES, need.alignment, need.memoryTypeBits};
					if (!(blocks[b].memory = allocate(whole, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, false))) break;
					if (!block_types) block_types = need.memoryTypeBits;
					heap_make(&blocks[b].heap, BLOCK_BYTES);
				}
				if (need.memoryTypeBits != block_types) break;
				uint32_t offset = heap_take(&blocks[b].heap, (uint32_t)need.size, (uint32_t)need.alignment);
				if (offset != UINT32_MAX) t.block = b, t.offset = offset, t.bytes = (uint32_t)need.size;
				else if (fresh && blocks[b].heap.count == 1 && blocks[b].heap.holes[0].size == BLOCK_BYTES) break; // too large even empty
			}
		if (t.block < MAX_BLOCKS) CHECK(vkBindImageMemory(device, t.image, blocks[t.block].memory, t.offset));
	}
	if (t.block == MAX_BLOCKS && !(t.memory = back_image(t.image))) {
		host_log("no GPU memory for a %ux%u texture", (unsigned)w, (unsigned)h);
		vkDestroyImage(device, t.image, NULL);
		return 0;
	}
	t.view = make_view(t.image, FORMAT, VK_IMAGE_ASPECT_COLOR_BIT);
	t.takes = (uint32_t)need.size, texture_bytes += t.takes;
	textures[next] = t;
	return next + 1;
}
void import_texture_destroy(wasmModuleInstance *i, U32 id) {
	(void)i;
	Texture *t = texture_at(id);
	if (!t) return;
	discard((Trash){.texture = *t});
	*t = (Texture){0};
}
// The stored pixels from the one that shows `from` to the one that shows the last before `to`.
static void stored(uint32_t from, uint32_t to, uint32_t size, uint32_t whole, uint32_t *first, uint32_t *count) {
	*first = from * size / whole;
	uint32_t end = (to * size + whole - 1) / whole;
	*count = (end < size ? end : size) - *first;
}
static void write_rgba(Texture *t, U32 x, U32 y, U32 w, U32 h, const uint8_t *data, U32 pitch);
void import_texture_write(wasmModuleInstance *i, U32 id, U32 x, U32 y, U32 w, U32 h, U32 data, U32 pitch) {
	(void)i;
	Texture *t = texture_at(id);
	if (!t || !w || !h || x + w > t->whole_w || y + h > t->whole_h) return;
	write_rgba(t, x, y, w, h, at(data), pitch);
}
static void write_rgba(Texture *t, U32 x, U32 y, U32 w, U32 h, const uint8_t *data, U32 pitch) {
	const bool small = t->w != t->whole_w || t->h != t->whole_h;
	const uint32_t from_x = x, from_y = y, from_w = w, from_h = h;
	if (small) stored(from_x, from_x + from_w, t->w, t->whole_w, &x, &w), stored(from_y, from_y + from_h, t->h, t->whole_h, &y, &h);
	// The rows as a linear texture has them and the start on a page, which the console's GPU can copy by itself: but
	// it draws only a whole texture in the right place (vulkan4xenon's drawn uploads; a part came out in stripes,
	// Zombotron's ammunition), so a part starts off a page, which has the CPU copy it.
	uint32_t row = (((w + 31) & ~31u) * 4 + 255) & ~255u;
	const uint32_t off_page = x || y || w != t->w || h != t->h ? 256 : 0;
	const double started = now_ms();
	begin();
	if (!t->filled && (w < t->w || h < t->h)) {
		barrier(t->image, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
		VkClearColorValue none = {{0}};
		VkImageSubresourceRange all = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
		vkCmdClearColorImage(SLOT->commands, t->image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &none, 1, &all);
		barrier(t->image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
		t->filled = true;
	}
	for (uint32_t done = 0; done < h;) {
		begin();
		uint32_t start = ((SLOT->staging_used + 4095) & ~4095u) + off_page;
		uint32_t room = start < STAGING_BYTES ? (STAGING_BYTES - start) / row : 0, rows = h - done < room ? h - done : room;
		if (!rows) {
			submit(true);
			continue;
		}
		// What is split stays on the grid of 8 too.
		if (rows < h - done && rows > 8) rows &= ~7u;
		uint32_t offset = frame % SLOTS * STAGING_BYTES + start;
		for (uint32_t r = 0; small && r < rows; r++) {
			// The nearest of the pixels given.
			uint32_t row_at = ((y + done + r) * 2 + 1) * t->whole_h / (2 * t->h);
			row_at = row_at < from_y ? 0 : row_at - from_y < from_h ? row_at - from_y : from_h - 1;
			const uint8_t *from = data + row_at * pitch;
			for (uint32_t c = 0; c < w; c++) {
				uint32_t k = ((x + c) * 2 + 1) * t->whole_w / (2 * t->w);
				k = k < from_x ? 0 : k - from_x < from_w ? k - from_x : from_w - 1;
				memcpy(staging_map + offset + r * row + 4 * c, from + 4 * k, 4);
			}
		}
		for (uint32_t r = 0; !small && r < rows; r++) {
			const uint8_t *from = data + (done + r) * pitch;
#ifdef _ARCH_PPC
			// The next row's start, as memcpy fetches ahead within one row only.
			for (uint32_t b = 0; r + 1 < rows && b < w * 4 && b < 1024; b += 128) __asm__ volatile("dcbt 0, %0" : : "r"(from + pitch + b));
#endif
			memcpy(staging_map + offset + r * row, from, w * 4);
		}
		barrier(t->image, t->filled ? VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL : VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
		if (off_page) slow_pixels += w * rows;
		VkBufferImageCopy copy = {offset, row / 4, rows, {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {(int32_t)x, (int32_t)(y + done), 0}, {w, rows, 1}};
		vkCmdCopyBufferToImage(SLOT->commands, staging_buffer, t->image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &copy);
		barrier(t->image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
		t->filled = true;
		SLOT->staging_used = start + rows * row;
		done += rows;
	}
	writing += now_ms() - started, writes++, written_pixels += w * h;
}
// Waits for the GPU, then copies a rectangle out, its rows packed.
U32 import_texture_read(wasmModuleInstance *i, U32 id, U32 x, U32 y, U32 w, U32 h, U32 to) {
	(void)i;
	Texture *t = texture_at(id);
	if (!t || !w || !h || x + w > t->whole_w || y + h > t->whole_h) return 0;
	if (!t->filled) {
		memset(at(to), 0, w * h * 4);
		return 1;
	}
	const bool small = t->w != t->whole_w || t->h != t->whole_h;
	const uint32_t to_x = x, to_y = y, to_w = w, to_h = h;
	if (small) stored(to_x, to_x + to_w, t->w, t->whole_w, &x, &w), stored(to_y, to_y + to_h, t->h, t->whole_h, &y, &h);
	// Rows as a linear texture has them, as texture writes give them: the console's GPU copies only those by itself,
	// and other widths came back shifted a little more each row (Zombotron's packed pictures, in stripes).
	const uint32_t row = (((w + 31) & ~31u) * 4 + 255) & ~255u;
	if (readback_bytes < row * h) {
		if (readback_bytes) {
			CHECK(vkDeviceWaitIdle(device));
			vkDestroyBuffer(device, readback_buffer, NULL);
			vkFreeMemory(device, readback_memory, NULL);
		}
		readback_bytes = row * h < 1 << 20 ? 1 << 20 : row * h;
		readback_buffer = make_buffer(readback_bytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT, &readback_map, &readback_memory, true);
	}
	const double start = now_ms();
	begin();
	barrier(t->image, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
	VkBufferImageCopy copy = {0, row / 4, h, {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {(int32_t)x, (int32_t)y, 0}, {w, h, 1}};
	vkCmdCopyImageToBuffer(SLOT->commands, t->image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, readback_buffer, 1, &copy);
	barrier(t->image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
	submit(true);
	for (uint32_t r = 0; !small && r < h; r++) memcpy((uint8_t *)at(to) + r * w * 4, readback_map + r * row, w * 4);
	for (uint32_t r = 0; small && r < to_h; r++)
		for (uint32_t k = 0; k < to_w; k++) {
			const uint32_t from = ((to_y + r) * t->h / t->whole_h - y) * row + ((to_x + k) * t->w / t->whole_w - x) * 4;
			memcpy((uint8_t *)at(to) + 4 * (r * to_w + k), readback_map + from, 4);
		}
	reading += now_ms() - start, reads++, read_pixels += w * h;
	return 1;
}

// Words to GPU memory in the console's order; a vertex's third is four bytes of colour.
static void copy_words(uint8_t *to, uint32_t from, uint32_t words, bool vertices) {
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
	volatile uint32_t *out = (volatile uint32_t *)to;
	const uint8_t *in = at(from);
	for (uint32_t i = 0; i < words; i++) {
		uint32_t v;
		memcpy(&v, in + 4 * i, 4);
		out[i] = vertices && i % 3 == 2 ? v : __builtin_bswap32(v);
	}
#else
	(void)vertices;
	memcpy(to, at(from), words * 4);
#endif
}
U32 import_mesh_create(wasmModuleInstance *i, U32 vertices_at, U32 vertices, U32 indices_at, U32 indices) {
	(void)i;
	static uint32_t next;
	uint32_t tries = 0, bytes = (vertices * VERTEX_BYTES + indices * 4 + 63) & ~63u;
	while (tries < MAX_MESHES && meshes[next].used) next = (next + 1) % MAX_MESHES, tries++;
	if (tries == MAX_MESHES || !vertices || !indices) return 0;
	uint32_t offset = heap_take(&geometry, bytes, 64);
	if (offset == UINT32_MAX) {
		submit(true); // what waits to be freed may be enough
		CHECK(vkDeviceWaitIdle(device));
		empty_trash(true);
		if ((offset = heap_take(&geometry, bytes, 64)) == UINT32_MAX) {
			static bool said;
			if (!said) host_log("out of room for shapes"), said = true;
			return 0;
		}
	}
	meshes[next] = (Mesh){offset, offset + vertices * VERTEX_BYTES, bytes, true}, geometry_used += bytes;
	copy_words(geometry_map + offset, vertices_at, vertices * 3, true);
	copy_words(geometry_map + offset + vertices * VERTEX_BYTES, indices_at, indices, false);
	return next + 1;
}
void import_mesh_destroy(wasmModuleInstance *i, U32 id) {
	(void)i;
	if (!id || id > MAX_MESHES || !meshes[id - 1].used) return;
	discard((Trash){.is_mesh = true, .mesh = meshes[id - 1]});
	meshes[id - 1].used = false;
}

static VkRenderPass make_pass(VkFormat format, uint32_t count, bool clear, bool stencil, VkImageLayout rest) {
	bool many = count > 1;
	VkAttachmentDescription a[3] = {
		{0, format, (VkSampleCountFlagBits)count, clear ? VK_ATTACHMENT_LOAD_OP_CLEAR : VK_ATTACHMENT_LOAD_OP_LOAD,
			many ? VK_ATTACHMENT_STORE_OP_DONT_CARE : VK_ATTACHMENT_STORE_OP_STORE, VK_ATTACHMENT_LOAD_OP_DONT_CARE, VK_ATTACHMENT_STORE_OP_DONT_CARE,
			clear ? VK_IMAGE_LAYOUT_UNDEFINED : rest, many ? VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL : rest},
		{0, depth_format, (VkSampleCountFlagBits)count, VK_ATTACHMENT_LOAD_OP_CLEAR, VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_ATTACHMENT_LOAD_OP_CLEAR,
			VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL},
		{0, format, VK_SAMPLE_COUNT_1_BIT, VK_ATTACHMENT_LOAD_OP_DONT_CARE, VK_ATTACHMENT_STORE_OP_STORE, VK_ATTACHMENT_LOAD_OP_DONT_CARE,
			VK_ATTACHMENT_STORE_OP_DONT_CARE, VK_IMAGE_LAYOUT_UNDEFINED, rest}};
	VkAttachmentReference color = {0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL}, depth = {1, VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL},
		resolve = {2, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
	VkSubpassDescription sub = {.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS, .colorAttachmentCount = 1, .pColorAttachments = &color,
		.pResolveAttachments = many ? &resolve : NULL, .pDepthStencilAttachment = stencil ? &depth : NULL};
	VkAccessFlags both = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
	VkSubpassDependency order[2] = {
		{VK_SUBPASS_EXTERNAL, 0, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_ACCESS_MEMORY_WRITE_BIT, both, 0},
		{0, VK_SUBPASS_EXTERNAL, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_ACCESS_MEMORY_WRITE_BIT, both, 0}};
	VkRenderPassCreateInfo info = {VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO, NULL, 0, many ? 3 : stencil ? 2 : 1, a, 1, &sub, 2, order};
	VkRenderPass pass;
	CHECK(vkCreateRenderPass(device, &info, NULL, &pass));
	return pass;
}
static VkFramebuffer make_framebuffer(VkRenderPass pass, const VkImageView *views, uint32_t count, uint32_t w, uint32_t h) {
	VkFramebufferCreateInfo info = {VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO, NULL, 0, pass, count, views, w, h, 1};
	VkFramebuffer f;
	CHECK(vkCreateFramebuffer(device, &info, NULL, &f));
	return f;
}

// Multisampled edges: 1, 2 or 4 samples. What depends on the count is made again.
void import_set_samples(wasmModuleInstance *i, U32 count) {
	(void)i;
	count = count >= 4 ? 4 : count >= 2 ? 2 : 1;
	if (screen_pass && count == samples) return;
	if (SLOT->recording) submit(true);
	CHECK(vkDeviceWaitIdle(device));
	if (screen_pass) {
		for (uint32_t n = 0; n < screen_count; n++) vkDestroyFramebuffer(device, screen_framebuffers[n], NULL);
		for (VkPipeline *p = &pipelines[0][0][0][0]; p < &pipelines[1][0][0][0]; p++) {
			if (*p) vkDestroyPipeline(device, *p, NULL);
			*p = VK_NULL_HANDLE;
		}
		vkDestroyRenderPass(device, screen_pass, NULL);
		vkDestroyImageView(device, many_depth_view, NULL);
		vkDestroyImage(device, many_depth, NULL);
		vkFreeMemory(device, many_depth_memory, NULL);
		if (many_image) {
			vkDestroyImageView(device, many_view, NULL);
			vkDestroyImage(device, many_image, NULL);
			vkFreeMemory(device, many_memory, NULL);
			many_image = VK_NULL_HANDLE;
		}
	}
	samples = count;
	screen_pass = make_pass(SCREEN_FORMAT, count, true, true, swapchain ? VK_IMAGE_LAYOUT_PRESENT_SRC_KHR : VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
	many_depth = make_depth(WIDTH, HEIGHT, count, &many_depth_memory, &many_depth_view);
	if (count > 1) {
		many_image = new_image(WIDTH, HEIGHT, count, SCREEN_FORMAT, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSIENT_ATTACHMENT_BIT);
		if (!many_image || !(many_memory = back_image(many_image))) host_fail("no memory for %u samples", (unsigned)count);
		many_view = make_view(many_image, SCREEN_FORMAT, VK_IMAGE_ASPECT_COLOR_BIT);
	}
	for (uint32_t n = 0; n < screen_count; n++) {
		VkImageView views[3] = {count > 1 ? many_view : screen_views[n], many_depth_view, screen_views[n]};
		screen_framebuffers[n] = make_framebuffer(screen_pass, views, count > 1 ? 3 : 2, WIDTH, HEIGHT);
	}
}

static VkShaderModule module_for(const char *name) {
	for (unsigned n = 0; n < game_shader_count; n++) {
		if (strcmp(game_shaders[n].name, name)) continue;
		VkShaderModuleCreateInfo info = {VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, NULL, 0, game_shaders[n].bytes, game_shaders[n].words};
		VkShaderModule m;
		CHECK(vkCreateShaderModule(device, &info, NULL, &m));
		return m;
	}
	host_fail("no shader %s", name);
}
#define F(x) VK_BLEND_FACTOR_##x
#define O(x) VK_BLEND_OP_##x
// Colour then alpha, on premultiplied colours: player/src/gfx.rs names them.
static const VkPipelineColorBlendAttachmentState blend_states[BLENDS] = {
	{1, F(ONE), F(ONE_MINUS_SRC_ALPHA), O(ADD), F(ONE), F(ONE_MINUS_SRC_ALPHA), O(ADD), 0}, // normal
	{1, F(ONE), F(ONE), O(ADD), F(ONE), F(ONE_MINUS_SRC_ALPHA), O(ADD), 0}, // add
	{1, F(ONE), F(ONE), O(REVERSE_SUBTRACT), F(ONE), F(ONE_MINUS_SRC_ALPHA), O(ADD), 0}, // subtract
	{1, F(DST_COLOR), F(ONE_MINUS_SRC_ALPHA), O(ADD), F(ONE), F(ONE_MINUS_SRC_ALPHA), O(ADD), 0}, // multiply
	{1, F(ONE), F(ONE_MINUS_SRC_COLOR), O(ADD), F(ONE), F(ONE_MINUS_SRC_ALPHA), O(ADD), 0}, // screen
	{1, F(ONE), F(ONE), O(MAX), F(ONE), F(ONE_MINUS_SRC_ALPHA), O(ADD), 0}, // lighten
	{1, F(ZERO), F(ONE_MINUS_SRC_ALPHA), O(ADD), F(ZERO), F(ONE_MINUS_SRC_ALPHA), O(ADD), 0}, // erase
	{1, F(ZERO), F(SRC_ALPHA), O(ADD), F(ZERO), F(SRC_ALPHA), O(ADD), 0}, // alpha
	{1, F(ONE_MINUS_DST_COLOR), F(ONE_MINUS_SRC_ALPHA), O(ADD), F(ONE), F(ONE_MINUS_SRC_ALPHA), O(ADD), 0}, // invert
};
#undef F
#undef O
static VkPipeline pipeline_for(uint32_t target, uint32_t shader, uint32_t blend, uint32_t mask) {
	if (shader >= SHADERS || blend >= BLENDS || mask >= MASKS) host_fail("a pipeline %u, %u, %u", (unsigned)shader, (unsigned)blend, (unsigned)mask);
	VkPipeline *p = &pipelines[target][shader][blend][mask];
	if (*p) return *p;
	VkPipelineShaderStageCreateInfo stages[2] = {
		{VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_VERTEX_BIT, vertex_module, "main", NULL},
		{VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, NULL, 0, VK_SHADER_STAGE_FRAGMENT_BIT, fragment_modules[shader], "main", NULL}};
	VkVertexInputBindingDescription binding = {0, VERTEX_BYTES, VK_VERTEX_INPUT_RATE_VERTEX};
	VkVertexInputAttributeDescription attributes[2] = {{0, 0, VK_FORMAT_R32G32_SFLOAT, 0}, {1, 0, VK_FORMAT_R8G8B8A8_UNORM, 8}};
	VkPipelineVertexInputStateCreateInfo input = {VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO, NULL, 0, 1, &binding, 2, attributes};
	VkPipelineInputAssemblyStateCreateInfo assembly = {VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO, .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST};
	VkPipelineViewportStateCreateInfo view = {VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO, .viewportCount = 1, .scissorCount = 1};
	VkPipelineRasterizationStateCreateInfo raster = {VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO, .polygonMode = VK_POLYGON_MODE_FILL,
		.cullMode = VK_CULL_MODE_NONE, .frontFace = VK_FRONT_FACE_COUNTER_CLOCKWISE, .lineWidth = 1};
	VkPipelineMultisampleStateCreateInfo many = {VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
		.rasterizationSamples = (VkSampleCountFlagBits)(target ? 1 : samples)};
	// Masks: none, drawing one, what's inside one, and taking one away.
	static const VkStencilOp pass_ops[MASKS] = {VK_STENCIL_OP_KEEP, VK_STENCIL_OP_INCREMENT_AND_CLAMP, VK_STENCIL_OP_KEEP, VK_STENCIL_OP_DECREMENT_AND_CLAMP};
	VkStencilOpState face = {VK_STENCIL_OP_KEEP, pass_ops[mask], VK_STENCIL_OP_KEEP, VK_COMPARE_OP_EQUAL, 0xff, 0xff, 0};
	VkPipelineDepthStencilStateCreateInfo stencil = {VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO, .depthCompareOp = VK_COMPARE_OP_ALWAYS,
		.stencilTestEnable = mask != 0, .front = face, .back = face};
	VkPipelineColorBlendAttachmentState state = blend_states[blend];
	state.colorWriteMask = mask == 1 || mask == 3 ? 0 : 15;
	VkPipelineColorBlendStateCreateInfo blending = {VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO, .attachmentCount = 1, .pAttachments = &state};
	VkDynamicState dynamic[3] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR, VK_DYNAMIC_STATE_STENCIL_REFERENCE};
	VkPipelineDynamicStateCreateInfo moving = {VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO, .dynamicStateCount = 3, .pDynamicStates = dynamic};
	VkGraphicsPipelineCreateInfo info = {VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, .stageCount = 2, .pStages = stages,
		.pVertexInputState = &input, .pInputAssemblyState = &assembly, .pViewportState = &view, .pRasterizationState = &raster,
		.pMultisampleState = &many, .pDepthStencilState = target == 1 ? NULL : &stencil, .pColorBlendState = &blending, .pDynamicState = &moving,
		.layout = pipeline_layout, .renderPass = target ? texture_passes[1][target - 1] : screen_pass};
	VkResult r = vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &info, NULL, p);
	if (r) host_fail("pipeline %u/%u/%u for %u: %d", (unsigned)shader, (unsigned)blend, (unsigned)mask, (unsigned)target, (int)r);
	return *p;
}
static VkDescriptorSet set_for(Texture *t, uint32_t sampler) {
	VkDescriptorSet *s = &t->sets[sampler % SAMPLERS];
	if (*s) return *s;
	VkDescriptorSetAllocateInfo info = {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, NULL, pool, 1, &set_layout};
	if (vkAllocateDescriptorSets(device, &info, s)) return *s = VK_NULL_HANDLE;
	VkDescriptorImageInfo image = {samplers[sampler % SAMPLERS], t->view, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL};
	VkWriteDescriptorSet write = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, NULL, *s, 0, 0, 1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, &image, NULL, NULL};
	vkUpdateDescriptorSets(device, 1, &write, 0, NULL);
	return *s;
}

// Records whole passes: player/src/gfx.rs writes the words.
void import_execute(wasmModuleInstance *i, U32 words, U32 count) {
	(void)i;
	begin();
	const double start = now_ms();
	VkCommandBuffer c = SLOT->commands;
	uint32_t target = 0, w = 0, h = 0, whole_w = 1, whole_h = 1, bound_mesh = 0, reference = UINT32_MAX;
	VkPipeline bound = VK_NULL_HANDLE;
	VkDescriptorSet bound_set = VK_NULL_HANDLE;
	bool skip = false;
#define WORD(n) rd32(words + 4 * (p + (n)))
	for (uint32_t p = 0; p < count;) {
		uint32_t op = WORD(0);
		p++;
		switch (op) {
		case OP_BEGIN: { // target, flags, clear colour
			Texture *t = texture_at(WORD(0));
			uint32_t flags = WORD(1);
			VkClearValue clears[2] = {{{{0}}}};
			for (int n = 0; n < 4; n++) {
				uint32_t v = WORD(2 + n);
				memcpy(&clears[0].color.float32[n], &v, 4);
			}
			skip = WORD(0) && (!t || t->w > MAX_TARGET_SIDE || t->h > MAX_TARGET_SIDE);
			p += 6;
			if (skip) break;
			VkFramebuffer f;
			VkRenderPass pass;
			if (t) {
				bool stencil = flags & BEGIN_STENCIL, clear = flags & BEGIN_CLEAR || !t->filled;
				if (!(flags & BEGIN_CLEAR)) memset(clears, 0, sizeof clears);
				if (stencil && t->w * t->h > LARGE_STENCIL) large_used = shown;
				if (stencil && !t->depth && !t->shared_depth && !share_depth(t)) t->depth = make_depth(t->w, t->h, 1, &t->depth_memory, &t->depth_view);
				c = SLOT->commands;
				VkImageView views[2] = {t->view, t->depth_view};
				if (!t->framebuffers[stencil])
					t->framebuffers[stencil] = make_framebuffer(texture_passes[1][stencil], views, stencil ? 2 : 1, t->w, t->h);
				f = t->framebuffers[stencil], pass = texture_passes[clear][stencil];
				t->filled = true;
				target = stencil ? 2 : 1, w = t->w, h = t->h, whole_w = t->whole_w, whole_h = t->whole_h;
			} else {
				if (swapchain && !screen_acquired) {
					CHECK(vkAcquireNextImageKHR(device, swapchain, UINT64_MAX, SLOT->acquired, VK_NULL_HANDLE, &screen));
					screen_acquired = true;
				}
				f = screen_framebuffers[screen], pass = screen_pass;
				target = 0, w = whole_w = WIDTH, h = whole_h = HEIGHT;
			}
			VkRenderPassBeginInfo info = {VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, NULL, pass, f, {{0, 0}, {w, h}}, target == 1 ? 1 : 2, clears};
			vkCmdBeginRenderPass(c, &info, VK_SUBPASS_CONTENTS_INLINE);
			VkViewport viewport = {0, 0, (float)w, (float)h, 0, 1};
			VkRect2D scissor = {{0, 0}, {w, h}};
			vkCmdSetViewport(c, 0, 1, &viewport);
			vkCmdSetScissor(c, 0, 1, &scissor);
			bound = VK_NULL_HANDLE, bound_set = VK_NULL_HANDLE, bound_mesh = 0, reference = UINT32_MAX;
			break;
		}
		case OP_END:
			if (!skip) vkCmdEndRenderPass(c);
			break;
		case OP_SCISSOR: {
			uint32_t x = WORD(0), y = WORD(1), sw = WORD(2), sh = WORD(3);
			p += 4;
			if (skip) break;
			if (w != whole_w || h != whole_h) {
				x = x < whole_w ? x : whole_w, y = y < whole_h ? y : whole_h;
				sw = sw < whole_w - x ? sw : whole_w - x, sh = sh < whole_h - y ? sh : whole_h - y;
				uint32_t right = ((x + sw) * w + whole_w - 1) / whole_w, bottom = ((y + sh) * h + whole_h - 1) / whole_h;
				x = x * w / whole_w, y = y * h / whole_h, sw = right - x, sh = bottom - y;
			}
			x = x < w ? x : w, y = y < h ? y : h;
			VkRect2D scissor = {{(int32_t)x, (int32_t)y}, {sw < w - x ? sw : w - x, sh < h - y ? sh : h - y}};
			vkCmdSetScissor(c, 0, 1, &scissor);
			break;
		}
		case OP_DRAW: { // shader | blend | mask | sampler, a byte each; mesh, first index, indices, texture, stencil, push constants
			uint32_t state = WORD(0), mesh = WORD(1), first = WORD(2), indices = WORD(3), texture = WORD(4), stencil = WORD(5);
			uint32_t push[PUSH_WORDS];
			for (int n = 0; n < PUSH_WORDS; n++) push[n] = WORD(6 + n);
			p += 6 + PUSH_WORDS;
			if (skip || !mesh || mesh > MAX_MESHES || !meshes[mesh - 1].used || !indices) break;
			if (state & 0xff) {
				Texture *t = texture_at(texture);
				VkDescriptorSet set = t && t->filled ? set_for(t, state >> 24) : VK_NULL_HANDLE;
				if (!set) break;
				if (set != bound_set) vkCmdBindDescriptorSets(c, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline_layout, 0, 1, &set, 0, NULL);
				bound_set = set;
			}
			uint32_t mask = target == 1 ? 0 : state >> 16 & 0xff;
			VkPipeline pipeline = pipeline_for(target, state & 0xff, state >> 8 & 0xff, mask);
			if (pipeline != bound) vkCmdBindPipeline(c, VK_PIPELINE_BIND_POINT_GRAPHICS, bound = pipeline);
			if (mask && stencil != reference) vkCmdSetStencilReference(c, VK_STENCIL_FACE_FRONT_AND_BACK, reference = stencil);
			if (mesh != bound_mesh) {
				VkDeviceSize offset = meshes[mesh - 1].vertices;
				vkCmdBindVertexBuffers(c, 0, 1, &geometry_buffer, &offset);
				vkCmdBindIndexBuffer(c, geometry_buffer, meshes[mesh - 1].indices, VK_INDEX_TYPE_UINT32);
				bound_mesh = mesh;
			}
			vkCmdPushConstants(c, pipeline_layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof push, push);
			vkCmdDrawIndexed(c, indices, 1, first, 0, 0);
			draws++;
			break;
		}
		default: host_fail("command %u at word %u of %u", (unsigned)op, (unsigned)p, (unsigned)count);
		}
	}
#undef WORD
	recording += now_ms() - start;
}
void import_present(wasmModuleInstance *i) {
	(void)i;
	static double said;
	static uint32_t frames;
	frames++;
	const double now = now_ms();
	if (!shown || now - said >= 10000) {
		host_log("frame %u: %u draws, %u shown in %.1f s; for each, %.1f ms waiting for the GPU, %.1f recording, %.1f submitting; shapes %.1f MB in %u holes",
			(unsigned)shown, (unsigned)draws, (unsigned)frames, said ? (now - said) / 1000 : 0, waiting / frames, recording / frames, submitting / frames,
			geometry_used / 1048576.0, (unsigned)geometry.count);
		host_log("and %.1f pictures written, %u pixels, %u of them by the CPU, %.1f ms; %.1f read back, %u pixels, %.1f ms", (double)writes / frames, (unsigned)(written_pixels / frames), (unsigned)(slow_pixels / frames),
			writing / frames, (double)reads / frames, (unsigned)(read_pixels / frames), reading / frames);
		said = now, frames = 0, waiting = recording = submitting = reading = writing = 0;
		reads = writes = read_pixels = written_pixels = slow_pixels = 0;
	}
	draws = 0;
	if (platform_wants_frame(shown)) {
		static VkBuffer shot;
		static uint8_t *shot_map;
		if (!shot) shot = make_buffer(WIDTH * HEIGHT * 4, VK_BUFFER_USAGE_TRANSFER_DST_BIT, &shot_map, NULL, true);
		begin();
		VkBufferImageCopy copy = {0, WIDTH, HEIGHT, {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0}, {WIDTH, HEIGHT, 1}};
		uint32_t from = screen;
		vkCmdCopyImageToBuffer(SLOT->commands, screens[from], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, shot, 1, &copy);
		submit(true);
		platform_frame(shown, shot_map, WIDTH, HEIGHT);
	} else {
		submit(false);
	}
	shown++;
	// A level is drawn once, and its pictures need the room.
	if (large_used && shown > large_used + 30) drop_large_depths(), large_used = 0;
}

static bool make_swapchain(VkInstance instance) {
	uint32_t one = 1;
	VkDisplayPropertiesKHR display;
	if (vkGetPhysicalDeviceDisplayPropertiesKHR(physical, &one, &display) < 0 || !one) return false;
	VkDisplayModePropertiesKHR mode;
	if (vkGetDisplayModePropertiesKHR(physical, display.display, &one, &mode) < 0 || !one) return false;
	VkDisplaySurfaceCreateInfoKHR info = {VK_STRUCTURE_TYPE_DISPLAY_SURFACE_CREATE_INFO_KHR, .displayMode = mode.displayMode,
		.transform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR, .globalAlpha = 1, .alphaMode = VK_DISPLAY_PLANE_ALPHA_OPAQUE_BIT_KHR,
		.imageExtent = {WIDTH, HEIGHT}};
	VkSurfaceKHR surface;
	if (vkCreateDisplayPlaneSurfaceKHR(instance, &info, NULL, &surface)) return false;
	VkSwapchainCreateInfoKHR chain = {VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR, .surface = surface, .minImageCount = 3,
		.imageFormat = SCREEN_FORMAT, .imageColorSpace = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR, .imageExtent = {WIDTH, HEIGHT},
		.imageArrayLayers = 1, .imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT, .preTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
		.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR, .presentMode = VK_PRESENT_MODE_FIFO_KHR, .clipped = VK_TRUE};
	VkResult r = vkCreateSwapchainKHR(device, &chain, NULL, &swapchain);
	if (r) {
		host_log("no swapchain: %d; drawing off screen", (int)r);
		swapchain = VK_NULL_HANDLE;
		return false;
	}
	screen_count = 4;
	CHECK(vkGetSwapchainImagesKHR(device, swapchain, &screen_count, screens));
	return true;
}

void write_ppm(const char *path, const uint8_t *p, uint32_t w, uint32_t h) {
	FILE *f = fopen(path, "wb");
	uint8_t *rgb = malloc(w * h * 3);
	if (f && rgb) {
		fprintf(f, "P6 %u %u 255\n", (unsigned)w, (unsigned)h);
		for (uint32_t i = 0; i < w * h; i++) rgb[3 * i] = p[4 * i + 2], rgb[3 * i + 1] = p[4 * i + 1], rgb[3 * i + 2] = p[4 * i];
		fwrite(rgb, 3, w * h, f);
	}
	free(rgb);
	if (f) fclose(f);
}

// Before the title ends: the GPU goes back to XAM with nothing left to do.
void gpu_finish(void) {
	if (device) vkDeviceWaitIdle(device);
}

bool gpu_init(void) {
	static const char *const instance_extensions[] = {"VK_KHR_surface", "VK_KHR_display"}, *const device_extensions[] = {"VK_KHR_swapchain"};
#ifdef __XSDK__
	const bool display = !platform_wants_frame(UINT32_MAX);
#else
	const bool display = false;
#endif
	VkApplicationInfo app = {VK_STRUCTURE_TYPE_APPLICATION_INFO, .pApplicationName = "flashpoint-xenon", .apiVersion = VK_API_VERSION_1_0};
	VkInstanceCreateInfo make = {VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &app, .enabledExtensionCount = display ? 2 : 0,
		.ppEnabledExtensionNames = instance_extensions};
	VkInstance instance;
	CHECK(vkCreateInstance(&make, NULL, &instance));
	uint32_t one = 1;
	CHECK(vkEnumeratePhysicalDevices(instance, &one, &physical));
	if (!one) return false;
	VkFormatProperties has;
	vkGetPhysicalDeviceFormatProperties(physical, depth_format, &has);
	if (!(has.optimalTilingFeatures & VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT)) depth_format = VK_FORMAT_D32_SFLOAT_S8_UINT;
	float priority = 1;
	VkDeviceQueueCreateInfo queues = {VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueCount = 1, .pQueuePriorities = &priority};
	VkDeviceCreateInfo open = {VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &queues,
		.enabledExtensionCount = display, .ppEnabledExtensionNames = device_extensions};
	CHECK(vkCreateDevice(physical, &open, NULL, &device));
	vkGetDeviceQueue(device, 0, 0, &queue);
	textures = calloc(MAX_TEXTURES, sizeof *textures);
	meshes = calloc(MAX_MESHES, sizeof *meshes);
	trash = calloc(MAX_TRASH, sizeof *trash);
	if (!textures || !meshes || !trash) return false;
	for (int n = 0; n < SLOTS; n++) {
		VkCommandPoolCreateInfo p = {VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, NULL, VK_COMMAND_POOL_CREATE_TRANSIENT_BIT, 0};
		CHECK(vkCreateCommandPool(device, &p, NULL, &slots[n].pool));
		VkCommandBufferAllocateInfo c = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, slots[n].pool, VK_COMMAND_BUFFER_LEVEL_PRIMARY, 1};
		CHECK(vkAllocateCommandBuffers(device, &c, &slots[n].commands));
		VkFenceCreateInfo f = {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, NULL, 0};
		CHECK(vkCreateFence(device, &f, NULL, &slots[n].fence));
		VkSemaphoreCreateInfo s = {VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, NULL, 0};
		CHECK(vkCreateSemaphore(device, &s, NULL, &slots[n].acquired));
		CHECK(vkCreateSemaphore(device, &s, NULL, &slots[n].rendered));
	}
	geometry_buffer = make_buffer(GEOMETRY_BYTES, VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_INDEX_BUFFER_BIT, &geometry_map, NULL, false);
	heap_make(&geometry, GEOMETRY_BYTES);
	staging_buffer = make_buffer(SLOTS * STAGING_BYTES, VK_BUFFER_USAGE_TRANSFER_SRC_BIT, &staging_map, NULL, false);
	if (!display || !make_swapchain(instance)) {
		screen_count = 1;
		screens[0] = new_image(WIDTH, HEIGHT, 1, SCREEN_FORMAT, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
		if (!screens[0] || !back_image(screens[0])) return false;
	}
	for (uint32_t n = 0; n < screen_count; n++) screen_views[n] = make_view(screens[n], SCREEN_FORMAT, VK_IMAGE_ASPECT_COLOR_BIT);

	for (int n = 0; n < SAMPLERS; n++) { // 1: smooth, 2: repeating
		VkSamplerAddressMode mode = n & 2 ? VK_SAMPLER_ADDRESS_MODE_REPEAT : VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
		VkFilter filter = n & 1 ? VK_FILTER_LINEAR : VK_FILTER_NEAREST;
		VkSamplerCreateInfo s = {VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO, .magFilter = filter, .minFilter = filter, .addressModeU = mode,
			.addressModeV = mode, .addressModeW = mode};
		CHECK(vkCreateSampler(device, &s, NULL, &samplers[n]));
	}
	VkDescriptorSetLayoutBinding b = {0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL};
	VkDescriptorSetLayoutCreateInfo l = {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, NULL, 0, 1, &b};
	CHECK(vkCreateDescriptorSetLayout(device, &l, NULL, &set_layout));
	VkDescriptorPoolSize size = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, MAX_TEXTURES * 2};
	VkDescriptorPoolCreateInfo d = {VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, NULL, VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT, MAX_TEXTURES * 2, 1, &size};
	CHECK(vkCreateDescriptorPool(device, &d, NULL, &pool));
	VkPushConstantRange push = {VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, PUSH_WORDS * 4};
	VkPipelineLayoutCreateInfo p = {VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, NULL, 0, 1, &set_layout, 1, &push};
	CHECK(vkCreatePipelineLayout(device, &p, NULL, &pipeline_layout));
	vertex_module = module_for("flash_vs");
	static const char *const names[SHADERS] = {"color_fs", "plain_fs", "bitmap_fs", "gradient_fs"};
	for (int n = 0; n < SHADERS; n++) fragment_modules[n] = module_for(names[n]);
	for (int clear = 0; clear < 2; clear++)
		for (int stencil = 0; stencil < 2; stencil++)
			texture_passes[clear][stencil] = make_pass(FORMAT, 1, clear, stencil, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
	import_set_samples(NULL, 4);
	return true;
}
