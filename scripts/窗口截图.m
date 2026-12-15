#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

// 仅向本应用的主菜单发送快捷键，不需要辅助功能权限。
// 必须异步到下一个主队列周期：run_on_main_thread 的闭包在事件循环回调锁内执行，
// 同步触发 terminate 会重入事件循环（AppState::exit 再取同一把锁）而卡死，
// 表现为应用不退出、外部 Apple Event quit 也无人处理。
void p3_command_q(void) {
    NSEvent *key = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:NSEventModifierFlagCommand timestamp:NSProcessInfo.processInfo.systemUptime
        windowNumber:NSApp.keyWindow.windowNumber context:nil characters:@"q"
        charactersIgnoringModifiers:@"q" isARepeat:NO keyCode:12];
    // 与用户在前台按 ⌘Q 一致，先把本应用激活；后台进程的快捷键事件可能被忽略。
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSApp activateIgnoringOtherApps:YES];
        [NSApp.mainMenu performKeyEquivalent:key];
    });
}

void p3_snapshot(WKWebView *view, const char *path) {
    NSString *file = [NSString stringWithUTF8String:path];
    [view takeSnapshotWithConfiguration:nil completionHandler:^(NSImage *image, NSError *error) {
        if (error || !image) return;
        NSBitmapImageRep *bitmap = [NSBitmapImageRep imageRepWithData:image.TIFFRepresentation];
        [[bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}]
            writeToFile:file atomically:YES];
    }];
}
