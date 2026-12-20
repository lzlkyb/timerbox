/**
 * 触发浏览器 / WebView 下载。抽出来统一处理两个容易踩的坑：
 * 1. 链接必须挂进 DOM 再 click，部分 WebView 对游离节点不触发下载；
 * 2. revokeObjectURL 不能紧跟在 click 之后同步调用，WebView 往往在 click 返回后才开始读
 *    Blob，同步释放会让下载被取消或得到空文件，所以延迟 1 秒再释放。
 */
export function downloadBlob(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.style.display = "none";
  document.body.appendChild(a);
  try {
    a.click();
  } finally {
    a.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
}
