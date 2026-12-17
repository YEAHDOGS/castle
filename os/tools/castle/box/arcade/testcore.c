/* A libretro core that is a test card, not a game: for checking "Play on the castle" on a
 * castle computer (picture, sound, buttons, sticks, save, saved state, and how long a press
 * takes to show) without any game or emulator core. Not installed by anything.
 *
 *   gcc -O2 -shared -fPIC -o castletest_libretro.so testcore.c          drawn by the processor
 *   gcc -O2 -shared -fPIC -DHW -o castletesthw_libretro.so testcore.c   drawn by the graphics card
 *
 * What it shows: a bar that moves one step a frame; sixteen squares along the bottom, one
 * for each button in RetroPad order, lit while held; two dots that follow the sticks; a
 * large square that goes from black to white while any button is held (what the delay is
 * measured by); the frame number as 24 black or white squares along the top. Sound: a tone
 * while any button is held. Its save file counts how many times it was started. */
#include <math.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* The few parts of libretro.h (MIT, the libretro team) a core this small needs. */
#define API __attribute__((visibility("default")))
#define ENV_SET_PIXEL_FORMAT 10
#define ENV_SET_HW_RENDER 14
#define ENV_SET_SUPPORT_NO_GAME 18
#define PIXEL_XRGB8888 1
#define DEVICE_JOYPAD 1
#define DEVICE_ANALOG 5
#define MEMORY_SAVE_RAM 0
#define HW_FRAME ((void *)-1)
struct system_info { const char *library_name, *library_version, *valid_extensions; bool need_fullpath, block_extract; };
struct geometry { unsigned base_width, base_height, max_width, max_height; float aspect_ratio; };
struct timing { double fps, sample_rate; };
struct av_info { struct geometry geometry; struct timing timing; };
struct game_info { const char *path; const void *data; size_t size; const char *meta; };
typedef bool (*environ_t)(unsigned, void *);
typedef void (*video_t)(const void *, unsigned, unsigned, size_t);
typedef void (*audio_t)(int16_t, int16_t);
typedef size_t (*audio_batch_t)(const int16_t *, size_t);
typedef void (*poll_t)(void);
typedef int16_t (*state_t)(unsigned, unsigned, unsigned, unsigned);
typedef void (*proc_t)(void);
struct hw_render {
  int context_type; void (*context_reset)(void); uintptr_t (*get_current_framebuffer)(void);
  proc_t (*get_proc_address)(const char *); bool depth, stencil, bottom_left_origin;
  unsigned version_major, version_minor; bool cache_context; void (*context_destroy)(void); bool debug_context;
};

static environ_t env;
static video_t video;
static audio_batch_t audio;
static poll_t poll_input;
static state_t input;
static struct { uint32_t frame; double phase; } at;
static uint8_t save[8192];

#ifdef HW
#define W 960
#define H 720
static struct hw_render hw;
static void (*ClearColor)(float, float, float, float);
static void (*Clear)(unsigned);
static void (*Scissor)(int, int, int, int);
static void (*Enable)(unsigned);
static void (*Disable)(unsigned);
static void (*BindFramebuffer)(unsigned, unsigned);
static void reset(void) {
  ClearColor = (void *)hw.get_proc_address("glClearColor");
  Clear = (void *)hw.get_proc_address("glClear");
  Scissor = (void *)hw.get_proc_address("glScissor");
  Enable = (void *)hw.get_proc_address("glEnable");
  Disable = (void *)hw.get_proc_address("glDisable");
  BindFramebuffer = (void *)hw.get_proc_address("glBindFramebuffer");
}
static void box(int x, int y, int w, int h, uint32_t c) {
  Scissor(x * W / 320, H - (y + h) * H / 240, w * W / 320, h * H / 240);
  ClearColor(((c >> 16) & 255) / 255.f, ((c >> 8) & 255) / 255.f, (c & 255) / 255.f, 1);
  Clear(0x4000);
}
#else
#define W 320
#define H 240
static uint32_t screen[W * H];
static void box(int x, int y, int w, int h, uint32_t c) {
  for (int j = y; j < y + h; j++)
    for (int i = x; i < x + w; i++)
      if (i >= 0 && i < W && j >= 0 && j < H) screen[j * W + i] = c;
}
#endif

API unsigned retro_api_version(void) { return 1; }
API void retro_set_environment(environ_t e) { bool yes = true; env = e; e(ENV_SET_SUPPORT_NO_GAME, &yes); }
API void retro_set_video_refresh(video_t v) { video = v; }
API void retro_set_audio_sample(audio_t a) { (void)a; }
API void retro_set_audio_sample_batch(audio_batch_t a) { audio = a; }
API void retro_set_input_poll(poll_t p) { poll_input = p; }
API void retro_set_input_state(state_t s) { input = s; }
API void retro_init(void) {}
API void retro_deinit(void) {}
API void retro_set_controller_port_device(unsigned p, unsigned d) { (void)p; (void)d; }
API void retro_get_system_info(struct system_info *i) { memset(i, 0, sizeof *i); i->library_name = "Castle test card"; i->library_version = "1"; i->valid_extensions = "castletest"; i->need_fullpath = true; }
API void retro_get_system_av_info(struct av_info *i) {
  i->geometry = (struct geometry){ W, H, W, H, 4.f / 3 };
  i->timing = (struct timing){ 60, 48000 };
}
API bool retro_load_game(const struct game_info *g) {
  int format = PIXEL_XRGB8888;
  (void)g;
#ifdef HW
  hw = (struct hw_render){ .context_type = 3, .context_reset = reset, .version_major = 3, .version_minor = 3, .bottom_left_origin = true };
  if (!env(ENV_SET_HW_RENDER, &hw)) return false;
#endif
  return env(ENV_SET_PIXEL_FORMAT, &format);
}
API void retro_run(void) {
  static bool counted;
  uint16_t held = 0;
  int16_t sound[800 * 2];
  if (!counted) { uint32_t n; memcpy(&n, save, 4); n++; memcpy(save, &n, 4); counted = true; }
  poll_input();
  for (int i = 0; i < 16; i++) if (input(0, DEVICE_JOYPAD, 0, i)) held |= 1 << i;
#ifdef HW
  BindFramebuffer(0x8D40, (unsigned)hw.get_current_framebuffer());
  Enable(0x0C11);
#endif
  box(0, 0, 320, 240, 0x203040);
  for (int i = 0; i < 24; i++) box(8 + i * 12, 8, 12, 12, (at.frame >> i) & 1 ? 0xffffff : 0x000000);
  box((at.frame * 2) % 320, 40, 8, 40, 0xffc040);
  box(120, 90, 80, 60, held ? 0xffffff : 0x000000);
  for (int s = 0; s < 2; s++) {
    int x = input(0, DEVICE_ANALOG, s, 0), y = input(0, DEVICE_ANALOG, s, 1), cx = s ? 260 : 60;
    box(cx - 30, 90, 60, 60, 0x101820);
    box(cx - 4 + x * 26 / 32768, 116 + y * 26 / 32768, 8, 8, 0x40ff80);
  }
  for (int i = 0; i < 16; i++) box(8 + i * 19, 200, 16, 16, (held >> i) & 1 ? 0xff4040 : 0x505860);
#ifdef HW
  Disable(0x0C11);
  video(HW_FRAME, W, H, 0);
#else
  video(screen, W, H, W * 4);
#endif
  for (int i = 0; i < 800; i++) {
    sound[i * 2] = sound[i * 2 + 1] = held ? (int16_t)(sin(at.phase) * 9000) : 0;
    at.phase += 2 * 3.14159265358979 * 440 / 48000;
  }
  audio(sound, 800);
  at.frame++;
}
API void retro_reset(void) { memset(&at, 0, sizeof at); }
API size_t retro_serialize_size(void) { return sizeof at; }
API bool retro_serialize(void *d, size_t n) { if (n < sizeof at) return false; memcpy(d, &at, sizeof at); return true; }
API bool retro_unserialize(const void *d, size_t n) { if (n < sizeof at) return false; memcpy(&at, d, sizeof at); return true; }
API void retro_cheat_reset(void) {}
API void retro_cheat_set(unsigned i, bool e, const char *c) { (void)i; (void)e; (void)c; }
API bool retro_load_game_special(unsigned t, const struct game_info *i, size_t n) { (void)t; (void)i; (void)n; return false; }
API void retro_unload_game(void) {}
API unsigned retro_get_region(void) { return 0; }
API void *retro_get_memory_data(unsigned id) { return id == MEMORY_SAVE_RAM ? save : NULL; }
API size_t retro_get_memory_size(unsigned id) { return id == MEMORY_SAVE_RAM ? sizeof save : 0; }
