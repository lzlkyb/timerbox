#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

// 仅向本应用的主菜单发送快捷键，不需要辅助功能权限。
void p3_command_q(void) {
    NSEvent *key = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
        modifierFlags:NSEventModifierFlagCommand timestamp:NSProcessInfo.processInfo.systemUptime
        windowNumber:NSApp.keyWindow.windowNumber context:nil characters:@"q"
        charactersIgnoringModifiers:@"q" isARepeat:NO keyCode:12];
    if (![NSApp.mainMenu performKeyEquivalent:key]) abort();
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
