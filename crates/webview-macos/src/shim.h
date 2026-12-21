/*
 * WenCode macOS WKWebView shim 的 C 接口。
 *
 * Objective-C 侧持有全部 AppKit/WebKit 对象，Rust 侧只保存不透明的 handle，
 * 通过本头文件声明的函数向主线程投递操作，并通过回调接收事件与安全决策请求。
 * 所有回调都在主线程执行；字符串均为 UTF-8，非 NULL 结尾的字符串必须配合长度使用。
 */
#ifndef WENCODE_MACOS_SHIM_H
#define WENCODE_MACOS_SHIM_H

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct WencodeWkCallbacks {
    void *ctx;
    void (*on_load_start)(void *ctx, const char *url);
    void (*on_load_finish)(void *ctx, const char *url, int ok, const char *error);
    void (*on_title)(void *ctx, const char *title);
    void (*on_message)(void *ctx, const char *json, size_t len, const char *origin);
    void (*on_focus)(void *ctx, int focused);
    void (*on_process_failed)(void *ctx, int kind, const char *detail);
    void (*on_closed)(void *ctx);
    int (*decide_navigation)(void *ctx, const char *url, int is_new_window, int is_main_frame, int is_user_initiated);
    int (*resolve_resource)(void *ctx, const char *url, unsigned char **out_bytes, size_t *out_len, char **out_mime);
} WencodeWkCallbacks;

/* 创建 WebView；返回不透明 handle（ARC 保活），失败时返回 NULL。 */
void *wencode_wk_create(const WencodeWkCallbacks *callbacks,
                        const char *scheme,
                        const char *bridge_script,
                        void *parent_nsview,
                        int transparent,
                        int devtools,
                        double x,
                        double y,
                        double width,
                        double height,
                        const char *title,
                        const char *user_agent);

/* 销毁 WebView、移除消息处理器并释放原生对象（必须主线程调用）。 */
void wencode_wk_destroy(void *handle);

void wencode_wk_load_html(void *handle, const char *html, const char *base_url);
void wencode_wk_load_url(void *handle, const char *url);
void wencode_wk_post_message(void *handle, const char *json, size_t len);
void wencode_wk_set_visible(void *handle, int visible);
void wencode_wk_set_bounds(void *handle, double x, double y, double width, double height);
void wencode_wk_set_zoom(void *handle, double zoom);
void wencode_wk_set_background(void *handle, double r, double g, double b, double a);
void wencode_wk_set_scripts_enabled(void *handle, int enabled);
void wencode_wk_focus(void *handle);
void wencode_wk_reload(void *handle, int ignore_cache);

/* 执行脚本；done 在主线程以结果 JSON 文本或错误信息回调。 */
void wencode_wk_evaluate(void *handle,
                         const char *script,
                         void (*done)(void *done_ctx, int ok, const char *json, const char *error),
                         void *done_ctx);

/* 把任务投递到主队列（dispatch_async_f）。 */
void wencode_main_async(void (*fn)(void *), void *ctx);

/* 在主线程启动 NSApplication 事件循环，阻塞直到进程退出或停止。 */
void wencode_run_main_loop(void);

/* 请求停止事件循环（可在任意线程调用）。 */
void wencode_stop_main_loop(void);

#ifdef __cplusplus
}
#endif

#endif /* WENCODE_MACOS_SHIM_H */
