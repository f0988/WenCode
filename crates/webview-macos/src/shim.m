/*
 * WenCode macOS WKWebView shim 实现。
 *
 * 所有代码都在主线程执行：Rust 侧通过 wencode_main_async 把命令投递到主队列，
 * 本文件中的对象只由主线程访问。字符串一律使用 UTF-8。
 */
#import <Foundation/Foundation.h>
#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#import <QuartzCore/QuartzCore.h>
#import <CoreFoundation/CoreFoundation.h>
#import <dispatch/dispatch.h>
#import <stdlib.h>
#import <string.h>

#import "shim.h"

static NSString *WenStringFromUTF8(const char *value) {
    if (value == NULL) {
        return @"";
    }
    NSString *string = [NSString stringWithUTF8String:value];
    return string ?: @"";
}

/* 把任意 JS 结果编码为 JSON 文本；字符串/数字/布尔/null 也能正确编码。 */
static NSString *WenJSONText(id value) {
    if (value == nil) {
        return @"null";
    }
    if ([value isKindOfClass:[NSString class]] ||
        [value isKindOfClass:[NSNumber class]] ||
        [value isKindOfClass:[NSNull class]]) {
        NSData *data = [NSJSONSerialization dataWithJSONObject:@[value] options:0 error:nil];
        NSString *array = data ? [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] : nil;
        if (array.length >= 2) {
            return [array substringWithRange:NSMakeRange(1, array.length - 2)];
        }
        return @"null";
    }
    if ([NSJSONSerialization isValidJSONObject:value]) {
        NSData *data = [NSJSONSerialization dataWithJSONObject:value options:0 error:nil];
        return data ? [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] : @"null";
    }
    NSString *description = [value description] ?: @"";
    return WenJSONText(description);
}

#pragma mark - WKWebView 子类（焦点事件）

@interface WenWebView : WKWebView
@property (nonatomic, assign) void (*focusCallback)(void *, int);
@property (nonatomic, assign) void *focusContext;
@end

@implementation WenWebView
- (BOOL)becomeFirstResponder {
    BOOL ok = [super becomeFirstResponder];
    if (ok && self.focusCallback != NULL) {
        self.focusCallback(self.focusContext, 1);
    }
    return ok;
}
- (BOOL)resignFirstResponder {
    BOOL ok = [super resignFirstResponder];
    if (ok && self.focusCallback != NULL) {
        self.focusCallback(self.focusContext, 0);
    }
    return ok;
}
@end

#pragma mark - 页面消息处理器（window.webkit.messageHandlers.wencode）

@interface WenScriptHandler : NSObject <WKScriptMessageHandler>
@property (nonatomic, assign) WencodeWkCallbacks callbacks;
@end

@implementation WenScriptHandler
- (void)userContentController:(WKUserContentController *)userContentController
      didReceiveScriptMessage:(WKScriptMessage *)message {
    (void)userContentController;
    WencodeWkCallbacks cb = self.callbacks;
    if (cb.on_message == NULL) {
        return;
    }
    id body = message.body;
    NSString *text = @"";
    if ([body isKindOfClass:[NSString class]]) {
        text = (NSString *)body;
    } else if (body != nil) {
        if ([NSJSONSerialization isValidJSONObject:body]) {
            NSData *data = [NSJSONSerialization dataWithJSONObject:body options:0 error:nil];
            if (data) {
                text = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] ?: @"";
            }
        } else {
            text = [body description] ?: @"";
        }
    }
    NSData *utf8 = [text dataUsingEncoding:NSUTF8StringEncoding];
    if (utf8 == nil) {
        return;
    }
    NSString *origin = message.webView.URL.absoluteString;
    if (origin.length == 0) {
        origin = @"null";
    }
    cb.on_message(cb.ctx, (const char *)utf8.bytes, (size_t)utf8.length, origin.UTF8String);
}
@end

#pragma mark - 自定义协议资源处理器

@interface WenSchemeHandler : NSObject <WKURLSchemeHandler>
@property (nonatomic, assign) WencodeWkCallbacks callbacks;
@end

@implementation WenSchemeHandler
- (void)webView:(WKWebView *)webView startURLSchemeTask:(id<WKURLSchemeTask>)urlSchemeTask {
    (void)webView;
    WencodeWkCallbacks cb = self.callbacks;
    NSURL *url = urlSchemeTask.request.URL;
    unsigned char *bytes = NULL;
    size_t len = 0;
    char *mime = NULL;
    int ok = 0;
    if (cb.resolve_resource != NULL && url != nil) {
        ok = cb.resolve_resource(cb.ctx, url.absoluteString.UTF8String, &bytes, &len, &mime);
    }
    if (!ok) {
        if (bytes != NULL) {
            free(bytes);
        }
        if (mime != NULL) {
            free(mime);
        }
        NSError *error = [NSError errorWithDomain:NSURLErrorDomain
                                             code:NSURLErrorFileDoesNotExist
                                         userInfo:@{NSLocalizedDescriptionKey : @"资源不可用"}];
        @try {
            [urlSchemeTask didFailWithError:error];
        } @catch (NSException *exception) {
            (void)exception;
        }
        return;
    }

    void *buffer = (bytes != NULL) ? (void *)bytes : malloc(1);
    NSData *data = [NSData dataWithBytesNoCopy:buffer length:len freeWhenDone:YES];
    NSString *mimeType = (mime != NULL) ? WenStringFromUTF8(mime) : @"application/octet-stream";
    if (mime != NULL) {
        free(mime);
    }
    if (mimeType.length == 0) {
        mimeType = @"application/octet-stream";
    }
    NSURLResponse *response = [[NSURLResponse alloc] initWithURL:url
                                                        MIMEType:mimeType
                                           expectedContentLength:(NSInteger)len
                                                textEncodingName:nil];
    @try {
        [urlSchemeTask didReceiveResponse:response];
        [urlSchemeTask didReceiveData:data];
        [urlSchemeTask didFinish];
    } @catch (NSException *exception) {
        (void)exception;
    }
}
- (void)webView:(WKWebView *)webView stopURLSchemeTask:(id<WKURLSchemeTask>)urlSchemeTask {
    (void)webView;
    (void)urlSchemeTask;
}
@end

#pragma mark - 导航与加载事件

@interface WenNavigationDelegate : NSObject <WKNavigationDelegate>
@property (nonatomic, assign) WencodeWkCallbacks callbacks;
@end

@implementation WenNavigationDelegate
- (void)notifyFinish:(WKWebView *)webView error:(NSError *)error {
    WencodeWkCallbacks cb = self.callbacks;
    if (cb.on_load_finish == NULL) {
        return;
    }
    // 被策略取消或被新导航打断不算加载失败。
    if (error != nil && error.code == NSURLErrorCancelled) {
        return;
    }
    NSString *url = webView.URL.absoluteString ?: @"";
    if (error != nil) {
        cb.on_load_finish(cb.ctx, url.UTF8String, 0, error.localizedDescription.UTF8String);
    } else {
        cb.on_load_finish(cb.ctx, url.UTF8String, 1, NULL);
    }
}

- (void)webView:(WKWebView *)webView
    decidePolicyForNavigationAction:(WKNavigationAction *)navigationAction
                    decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler {
    WencodeWkCallbacks cb = self.callbacks;
    NSURL *url = navigationAction.request.URL;
    if (cb.decide_navigation == NULL || url == nil) {
        decisionHandler(WKNavigationActionPolicyAllow);
        return;
    }
    BOOL isNewWindow = (navigationAction.targetFrame == nil);
    BOOL isMainFrame = isNewWindow ? YES : navigationAction.targetFrame.isMainFrame;
    WKNavigationType type = navigationAction.navigationType;
    BOOL isUserInitiated = (type == WKNavigationTypeLinkActivated ||
                            type == WKNavigationTypeFormSubmitted ||
                            type == WKNavigationTypeBackForward);
    int allow = cb.decide_navigation(
        cb.ctx,
        url.absoluteString.UTF8String,
        isNewWindow ? 1 : 0,
        isMainFrame ? 1 : 0,
        isUserInitiated ? 1 : 0);
    decisionHandler(allow != 0 ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}

- (void)webView:(WKWebView *)webView didStartProvisionalNavigation:(WKNavigation *)navigation {
    (void)navigation;
    WencodeWkCallbacks cb = self.callbacks;
    if (cb.on_load_start != NULL) {
        NSString *url = webView.URL.absoluteString ?: @"";
        cb.on_load_start(cb.ctx, url.UTF8String);
    }
}

- (void)webView:(WKWebView *)webView didFinishNavigation:(WKNavigation *)navigation {
    (void)navigation;
    [self notifyFinish:webView error:nil];
}

- (void)webView:(WKWebView *)webView
    didFailProvisionalNavigation:(WKNavigation *)navigation
                       withError:(NSError *)error {
    (void)navigation;
    [self notifyFinish:webView error:error];
}

- (void)webView:(WKWebView *)webView
    didFailNavigation:(WKNavigation *)navigation
            withError:(NSError *)error {
    (void)navigation;
    [self notifyFinish:webView error:error];
}

- (void)webViewWebContentProcessDidTerminate:(WKWebView *)webView {
    (void)webView;
    WencodeWkCallbacks cb = self.callbacks;
    if (cb.on_process_failed != NULL) {
        cb.on_process_failed(cb.ctx, 0, "WebContent 进程已终止");
    }
}
@end

#pragma mark - 单个 WebView 的上下文

@interface WenContext : NSObject <NSWindowDelegate>
@property (nonatomic, assign) WencodeWkCallbacks callbacks;
@property (nonatomic, strong) WenWebView *webView;
@property (nonatomic, strong) NSWindow *window;
@property (nonatomic, strong) WenNavigationDelegate *navigationDelegate;
@property (nonatomic, strong) WenScriptHandler *scriptHandler;
@property (nonatomic, strong) WenSchemeHandler *schemeHandler;
@property (nonatomic, strong) WKWebViewConfiguration *configuration;
@property (nonatomic, assign) BOOL detached;
@property (nonatomic, copy) NSString *windowTitle;
@property (nonatomic, assign) BOOL inTeardown;
@end

@implementation WenContext
- (void)observeValueForKeyPath:(NSString *)keyPath
                      ofObject:(id)object
                        change:(NSDictionary<NSKeyValueChangeKey, id> *)change
                       context:(void *)context {
    if ([keyPath isEqualToString:@"title"] && object == self.webView) {
        if (!self.inTeardown && self.callbacks.on_title != NULL) {
            id value = change[NSKeyValueChangeNewKey];
            NSString *title = [value isKindOfClass:[NSString class]] ? (NSString *)value : @"";
            self.callbacks.on_title(self.callbacks.ctx, title.UTF8String);
        }
        return;
    }
    [super observeValueForKeyPath:keyPath ofObject:object change:change context:context];
}

- (void)windowWillClose:(NSNotification *)notification {
    (void)notification;
    if (self.inTeardown) {
        return;
    }
    if (self.callbacks.on_closed != NULL) {
        self.callbacks.on_closed(self.callbacks.ctx);
    }
}

- (void)dealloc {
    if (self.webView != nil) {
        @try {
            [self.webView removeObserver:self forKeyPath:@"title"];
        } @catch (NSException *exception) {
            (void)exception;
        }
    }
}
@end

#pragma mark - 辅助函数

static WenContext *WenContextFromHandle(void *handle) {
    if (handle == NULL) {
        return nil;
    }
    return (__bridge WenContext *)handle;
}

static void WenApplyBounds(WenContext *ctx, double x, double y, double width, double height) {
    if (ctx == nil || ctx.webView == nil) {
        return;
    }
    double w = width > 0.0 ? width : 1.0;
    double h = height > 0.0 ? height : 1.0;
    if (ctx.detached && ctx.window != nil) {
        // 独立窗口：按请求尺寸调整内容区，WebView 填满窗口（忽略 x/y 偏移）。
        [ctx.window setContentSize:NSMakeSize(w, h)];
        ctx.webView.frame = NSMakeRect(0.0, 0.0, w, h);
        return;
    }
    NSView *parent = ctx.webView.superview;
    if (parent != nil) {
        // 核心层的坐标原点在左上；AppKit 默认原点在左下，需要换算。
        double parentHeight = parent.bounds.size.height;
        double originY = parent.isFlipped ? y : (parentHeight - y - h);
        ctx.webView.frame = NSMakeRect(x, originY, w, h);
    } else {
        ctx.webView.frame = NSMakeRect(x, y, w, h);
    }
}

#pragma mark - C 接口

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
                        const char *user_agent) {
    if (callbacks == NULL) {
        return NULL;
    }
    @try {
        WencodeWkCallbacks cb = *callbacks;
        double w = width > 0.0 ? width : 1.0;
        double h = height > 0.0 ? height : 1.0;

        WenContext *ctx = nil;
        @autoreleasepool {
            ctx = [[WenContext alloc] init];
            ctx.callbacks = cb;
            ctx.detached = (parent_nsview == NULL);
            ctx.windowTitle = WenStringFromUTF8(title);

            WKWebViewConfiguration *configuration = [[WKWebViewConfiguration alloc] init];
            configuration.preferences.javaScriptCanOpenWindowsAutomatically = NO;
            if (@available(macOS 11.0, *)) {
                configuration.defaultWebpagePreferences.allowsContentJavaScript = YES;
            } else {
                configuration.preferences.javaScriptEnabled = YES;
            }
            if (devtools != 0) {
                @try {
                    [configuration.preferences setValue:@YES forKey:@"developerExtrasEnabled"];
                } @catch (NSException *exception) {
                    (void)exception;
                }
            }

            WKUserContentController *contentController = configuration.userContentController;
            WenScriptHandler *scriptHandler = [[WenScriptHandler alloc] init];
            scriptHandler.callbacks = cb;
            [contentController addScriptMessageHandler:scriptHandler name:@"wencode"];

            NSString *bridge = WenStringFromUTF8(bridge_script);
            WKUserScript *userScript =
                [[WKUserScript alloc] initWithSource:bridge
                                      injectionTime:WKUserScriptInjectionTimeAtDocumentStart
                                   forMainFrameOnly:NO];
            [contentController addUserScript:userScript];

            WenSchemeHandler *schemeHandler = [[WenSchemeHandler alloc] init];
            schemeHandler.callbacks = cb;
            NSString *schemeName = WenStringFromUTF8(scheme);
            if (schemeName.length > 0) {
                @try {
                    [configuration setURLSchemeHandler:schemeHandler forURLScheme:schemeName];
                } @catch (NSException *exception) {
                    (void)exception;
                }
            }

            WenNavigationDelegate *navigationDelegate = [[WenNavigationDelegate alloc] init];
            navigationDelegate.callbacks = cb;

            WenWebView *webView =
                [[WenWebView alloc] initWithFrame:NSMakeRect(x, y, w, h) configuration:configuration];
            webView.focusCallback = cb.on_focus;
            webView.focusContext = cb.ctx;
            webView.navigationDelegate = navigationDelegate;
            webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
            if (user_agent != NULL && user_agent[0] != '\0') {
                webView.customUserAgent = WenStringFromUTF8(user_agent);
            }
            if (transparent != 0) {
                webView.wantsLayer = YES;
                webView.layer.backgroundColor = [NSColor clearColor].CGColor;
                @try {
                    [webView setValue:@NO forKey:@"drawsBackground"];
                } @catch (NSException *exception) {
                    (void)exception;
                }
                if (@available(macOS 12.0, *)) {
                    webView.underPageBackgroundColor = [NSColor clearColor];
                }
            }

            [webView addObserver:ctx
                      forKeyPath:@"title"
                         options:NSKeyValueObservingOptionNew
                         context:NULL];

            ctx.webView = webView;
            ctx.configuration = configuration;
            ctx.scriptHandler = scriptHandler;
            ctx.schemeHandler = schemeHandler;
            ctx.navigationDelegate = navigationDelegate;

            if (parent_nsview != NULL) {
                NSView *parent = (__bridge NSView *)parent_nsview;
                [parent addSubview:webView];
            } else {
                NSWindow *window =
                    [[NSWindow alloc] initWithContentRect:NSMakeRect(x, y, w, h)
                                                styleMask:(NSWindowStyleMaskTitled |
                                                           NSWindowStyleMaskClosable |
                                                           NSWindowStyleMaskResizable |
                                                           NSWindowStyleMaskMiniaturizable)
                                                  backing:NSBackingStoreBuffered
                                                    defer:NO];
                window.title = ctx.windowTitle;
                window.releasedWhenClosed = NO;
                window.delegate = ctx;
                window.contentView = webView;
                ctx.window = window;
                [window makeKeyAndOrderFront:nil];
                [NSApp activateIgnoringOtherApps:YES];
            }
            WenApplyBounds(ctx, x, y, w, h);
        }
        return (__bridge_retained void *)ctx;
    } @catch (NSException *exception) {
        NSLog(@"WenCode: 创建 WKWebView 失败：%@", exception);
        return NULL;
    }
}

void wencode_wk_destroy(void *handle) {
    if (handle == NULL) {
        return;
    }
    @autoreleasepool {
        WenContext *ctx = (__bridge_transfer WenContext *)handle;
        ctx.inTeardown = YES;
        // 先清空回调，避免销毁过程中的 KVO/委托通知再进入 Rust。
        WencodeWkCallbacks empty = {0};
        ctx.callbacks = empty;

        WenNavigationDelegate *navigationDelegate = ctx.navigationDelegate;
        if (navigationDelegate != nil) {
            navigationDelegate.callbacks = empty;
            navigationDelegate = nil;
        }
        WenScriptHandler *scriptHandler = ctx.scriptHandler;
        if (scriptHandler != nil) {
            scriptHandler.callbacks = empty;
            if (ctx.configuration != nil) {
                @try {
                    [ctx.configuration.userContentController removeScriptMessageHandlerForName:@"wencode"];
                } @catch (NSException *exception) {
                    (void)exception;
                }
            }
            scriptHandler = nil;
        }
        WenSchemeHandler *schemeHandler = ctx.schemeHandler;
        if (schemeHandler != nil) {
            schemeHandler.callbacks = empty;
            schemeHandler = nil;
        }

        WenWebView *webView = ctx.webView;
        if (webView != nil) {
            @try {
                [webView removeObserver:ctx forKeyPath:@"title"];
            } @catch (NSException *exception) {
                (void)exception;
            }
            @try {
                [webView stopLoading];
            } @catch (NSException *exception) {
                (void)exception;
            }
            webView.navigationDelegate = nil;
            [webView removeFromSuperview];
        }
        ctx.webView = nil;
        ctx.navigationDelegate = nil;
        ctx.scriptHandler = nil;
        ctx.schemeHandler = nil;
        ctx.configuration = nil;

        NSWindow *window = ctx.window;
        if (window != nil) {
            window.delegate = nil;
            [window close];
            ctx.window = nil;
        }
    }
}

void wencode_wk_load_html(void *handle, const char *html, const char *base_url) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil) {
        return;
    }
    NSString *htmlString = WenStringFromUTF8(html);
    NSString *baseString = WenStringFromUTF8(base_url);
    NSURL *base = baseString.length > 0 ? [NSURL URLWithString:baseString] : nil;
    [ctx.webView loadHTMLString:htmlString baseURL:base];
}

void wencode_wk_load_url(void *handle, const char *url) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil) {
        return;
    }
    NSString *string = WenStringFromUTF8(url);
    NSURL *target = [NSURL URLWithString:string];
    if (target == nil) {
        return;
    }
    [ctx.webView loadRequest:[NSURLRequest requestWithURL:target]];
}

void wencode_wk_post_message(void *handle, const char *json, size_t len) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil || json == NULL) {
        return;
    }
    NSString *text = [[NSString alloc] initWithBytes:json
                                              length:len
                                            encoding:NSUTF8StringEncoding];
    if (text == nil) {
        return;
    }
    NSString *literal = WenJSONText(text);
    if (literal.length == 0) {
        return;
    }
    NSString *script = [NSString
        stringWithFormat:@"window.__wencodeReceive && window.__wencodeReceive(%@);", literal];
    [ctx.webView evaluateJavaScript:script completionHandler:nil];
}

void wencode_wk_set_visible(void *handle, int visible) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil) {
        return;
    }
    ctx.webView.hidden = (visible == 0);
    if (ctx.window != nil) {
        if (visible != 0) {
            [ctx.window orderFront:nil];
        } else {
            [ctx.window orderOut:nil];
        }
    }
}

void wencode_wk_set_bounds(void *handle, double x, double y, double width, double height) {
    WenContext *ctx = WenContextFromHandle(handle);
    WenApplyBounds(ctx, x, y, width, height);
}

void wencode_wk_set_zoom(void *handle, double zoom) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil) {
        return;
    }
    if (zoom > 0.0) {
        ctx.webView.pageZoom = zoom;
    }
}

void wencode_wk_set_background(void *handle, double r, double g, double b, double a) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil) {
        return;
    }
    NSColor *color = [NSColor colorWithSRGBRed:r green:g blue:b alpha:a];
    if (@available(macOS 12.0, *)) {
        ctx.webView.underPageBackgroundColor = color;
    }
    // 只有需要透明时才关闭 WKWebView 的默认不透明背景（私有 KVC，失败则忽略）。
    @try {
        [ctx.webView setValue:(a >= 0.999 ? @YES : @NO) forKey:@"drawsBackground"];
    } @catch (NSException *exception) {
        (void)exception;
    }
    if (ctx.window != nil) {
        ctx.window.opaque = (a >= 0.999);
        ctx.window.backgroundColor = color;
    }
}

void wencode_wk_set_scripts_enabled(void *handle, int enabled) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil) {
        return;
    }
    if (@available(macOS 11.0, *)) {
        ctx.webView.configuration.defaultWebpagePreferences.allowsContentJavaScript =
            (enabled != 0);
    } else {
        ctx.webView.configuration.preferences.javaScriptEnabled = (enabled != 0);
    }
}

void wencode_wk_focus(void *handle) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil) {
        return;
    }
    NSWindow *window = ctx.webView.window;
    if (window != nil) {
        [window makeFirstResponder:ctx.webView];
    }
}

void wencode_wk_reload(void *handle, int ignore_cache) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil) {
        return;
    }
    if (ignore_cache != 0) {
        [ctx.webView reloadFromOrigin];
    } else {
        [ctx.webView reload];
    }
}

void wencode_wk_evaluate(void *handle,
                         const char *script,
                         void (*done)(void *done_ctx, int ok, const char *json, const char *error),
                         void *done_ctx) {
    WenContext *ctx = WenContextFromHandle(handle);
    if (ctx == nil || ctx.webView == nil) {
        if (done != NULL) {
            done(done_ctx, 0, NULL, "WebView 不可用");
        }
        return;
    }
    NSString *source = WenStringFromUTF8(script);
    [ctx.webView
        evaluateJavaScript:source
         completionHandler:^(id result, NSError *error) {
           if (done == NULL) {
               return;
           }
           if (error != nil) {
               done(done_ctx, 0, NULL, error.localizedDescription.UTF8String);
               return;
           }
           NSString *json = WenJSONText(result);
           done(done_ctx, 1, json.UTF8String, NULL);
         }];
}

void wencode_main_async(void (*fn)(void *), void *ctx) {
    if (fn == NULL) {
        return;
    }
    dispatch_async_f(dispatch_get_main_queue(), ctx, fn);
}

void wencode_run_main_loop(void) {
    @autoreleasepool {
        NSApplication *app = [NSApplication sharedApplication];
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        [app run];
    }
}

void wencode_stop_main_loop(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            [NSApp stop:nil];
            // `stop:` 需要再处理一个事件才会让 -run 返回。
            NSEvent *event = [NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                                location:NSZeroPoint
                                           modifierFlags:0
                                               timestamp:0
                                            windowNumber:0
                                                 context:nil
                                                 subtype:0
                                                   data1:0
                                                   data2:0];
            [NSApp postEvent:event atStart:YES];
        }
    });
}
