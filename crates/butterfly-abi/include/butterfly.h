/*
 * butterfly.h - C ABI for the Butterfly runtime.
 * Handles are u32 ids. BF_INVALID (0xFFFFFFFF) means failure.
 * Return value 0 means success, -1 means error, unless noted.
 */
#ifndef BUTTERFLY_H
#define BUTTERFLY_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BF_INVALID UINT32_MAX

/* View kinds for bf_view_create. */
#define BF_KIND_CONTAINER 0u
#define BF_KIND_LABEL     1u
#define BF_KIND_BUTTON    2u
#define BF_KIND_TABLE     3u
#define BF_KIND_CANVAS    6u
#define BF_KIND_STACK     4u
#define BF_KIND_WEBVIEW   5u

#define BF_STACK_VERTICAL   0u
#define BF_STACK_HORIZONTAL 1u

#define BF_LAYOUT_LEADING  0u
#define BF_LAYOUT_TRAILING 1u
#define BF_LAYOUT_TOP      2u
#define BF_LAYOUT_BOTTOM   3u
#define BF_LAYOUT_CENTER_X 4u
#define BF_LAYOUT_CENTER_Y 5u
#define BF_LAYOUT_WIDTH    6u
#define BF_LAYOUT_HEIGHT   7u

/* Table row accessories for bf_table_append_row. */
#define BF_ACCESSORY_NONE       0u
#define BF_ACCESSORY_DISCLOSURE 1u
#define BF_ACCESSORY_CHECKMARK  2u

uint32_t bf_view_create(uint32_t kind);
int32_t  bf_view_set_text(uint32_t view, const char *text);
int32_t  bf_view_add_subview(uint32_t parent, uint32_t child);
int32_t  bf_stack_configure(uint32_t view, uint32_t axis, float spacing);
int32_t  bf_view_set_constraint(uint32_t view, uint32_t attribute, float constant);
int32_t  bf_view_add_relative_constraint(uint32_t view, uint32_t attribute,
                                         uint32_t related_view, uint32_t related_attribute,
                                         float constant);
int32_t  bf_webview_load_url(uint32_t view, const char *url);
int32_t  bf_webview_load_html(uint32_t view, const char *html, const char *base_url);
int32_t  bf_set_root(uint32_t view);
int32_t  bf_layout(float width, float height);

/* Removes every row from a table and scrolls it to the top. */
int32_t  bf_table_clear(uint32_t view);

/* Adds one row to a table. detail may be NULL. is_header != 0 makes a non-selectable header. */
int32_t  bf_table_append_row(uint32_t view, const char *title, const char *detail,
                             uint8_t is_header, uint32_t accessory);

/* Writes a text dump of the tree into buf. Returns bytes needed (excluding NUL). */
size_t   bf_dump(char *buf, size_t len);

/* Plays a 16-bit PCM WAV file and waits until it finishes. Returns 0, or -1 on failure. */
int32_t  bf_audio_play_wav(const char *path);

/* Callback invoked on the UI thread when a button is tapped. */
typedef void (*bf_tap_callback)(uint32_t view, void *ctx);

/* Callback invoked on the UI thread when a table row is tapped. */
typedef void (*bf_select_callback)(uint32_t view, uint32_t row, void *ctx);

/* Replaces a canvas's pixels. pixels must hold width * height * 4 RGBA bytes. */
int32_t  bf_canvas_set_pixels(uint32_t view, uint32_t width, uint32_t height,
                              const uint8_t *pixels, size_t len);

/* Called once per frame with the milliseconds since the previous frame. */
typedef void (*bf_frame_callback)(float dt_ms, void *ctx);

/* Called when a key is pressed (down = 1) or released (down = 0). */
typedef void (*bf_key_callback)(uint32_t code, uint8_t down, void *ctx);

/* Registers the per-frame and key callbacks. Pass NULL to clear one. */
void     bf_set_frame_callback(bf_frame_callback cb, void *ctx);
void     bf_set_key_callback(bf_key_callback cb, void *ctx);

/* Key codes delivered to bf_key_callback. */
#define BF_KEY_LEFT   1u
#define BF_KEY_RIGHT  2u
#define BF_KEY_UP     3u
#define BF_KEY_DOWN   4u
#define BF_KEY_SPACE  5u
#define BF_KEY_ESCAPE 6u
#define BF_KEY_ENTER  7u
#define BF_KEY_W      8u
#define BF_KEY_A      9u
#define BF_KEY_S      10u
#define BF_KEY_D      11u

/* Opens a window and runs the event loop until it closes. Returns 0, or -1 on failure. */
int32_t  bf_run(const char *title, uint32_t width, uint32_t height,
                bf_tap_callback on_tap, bf_select_callback on_select, void *ctx);


#ifdef __cplusplus
}
#endif

#endif /* BUTTERFLY_H */
