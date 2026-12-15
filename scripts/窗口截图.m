#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

// 仅向本应用的主菜单发送快捷键，不需要辅助功能权限。
// 返回 1 表示菜单处理了 ⌘Q（随后由 AppKit terminate 退出），0 表示没有匹配的菜单项。
// 不在这里 abort：进程直接崩掉只会留下一个信号，看不出是「应用没激活/菜单没建立」还是「退出被拦」。
int p3_command_q(void) {
    // 与用户在前台按 ⌘Q 一致，先把本应用激活；后台进程的快捷键事件可能被忽略。
    [NSApp activateIgnoringOtherApps:YES];
    NSEvent *key = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:NSEventModifierFlagCommand timestamp:NSProcessInfo.processInfo.systemUptime
        windowNumber:NSApp.keyWindow.windowNumber context:nil characters:@"q"
        charactersIgnoringModifiers:@"q" isARepeat:NO keyCode:12];
    return [NSApp.mainMenu performKeyEquivalent:key] ? 1 : 0;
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
