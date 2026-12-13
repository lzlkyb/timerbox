; TimerBox 安装器钩子。
;
; 只有一件事：把 MUI 的页头图改成「原尺寸」。
;
; 为什么必须要这一段：MUI 的默认策略是 FitControl —— 把 150×57 的页头图横向
; 拉伸铺满整条页头（向导宽约 480~500px，等于拉 3 倍多）。图形会被压扁、文字发虚。
; NoStretchNoCrop 让它按 150×57 原尺寸贴住不动，右边留白给页头标题文字。
;
; ⚠️ 取值只能从这三个里挑（见 NSIS 的 Interface.nsh:181-196）：
;      NoStretchNoCropNoAlign / NoStretchNoCrop / AspectFitHeight
;    写成 NoStretch 之类会被 NSIS 判为 unknown、**静默回退成 FitControl**
;    （只在 makensis 输出里留一行 warning）。第一次就踩了这个坑，构建产物看起来
;    一切正常，页头图却被拉了 3 倍。
;
; 为什么写在钩子里而不是改模板：Tauri 2 的 nsis 配置项没有暴露「拉伸策略」，
; 但 installerHooks 是在 MUI 的 define 段之前 include 的（installer.nsi 里
; `!include hooks` 在第 39 行，MUI_* 的 !define 在第 170 行之后），而 MUI 用
; MUI_DEFAULT 只补未定义项 —— 所以我们在这里先定义就赢。
;
; 卸载器页头图会自动继承这个值（Interface.nsh 里 UNBITMAP_STRETCH 默认取
; BITMAP_STRETCH），一张 define 同时管安装与卸载。
;
; 参考 NSIS 手册：Contrib\Modern UI 2\Interface.nsh 的 MUI_HEADERIMAGE_BITMAP_STRETCH。
!define MUI_HEADERIMAGE_BITMAP_STRETCH NoStretchNoCrop
