import { useEffect, useRef, useState } from "react";
import body from "../assets/pet/body-base.png";

/**
 * 玥玥状态视频的双缓冲播放器。
 *
 * 素材是「叠加版」MP4：512×1024，上半是颜色、下半是 alpha 灰度。
 * WebM 透明通道在 macOS WKWebView 会被丢弃，所以不用它；普通 H.264
 * 双平台都能解，运行时用 canvas 把下半灰度转成 alpha 合成透明。
 *
 * 换动作时保留旧画布的最后一帧，等新画布画好再交叉淡化。只需一个视频解码器，
 * 快速切回同一动作时也不会被旧片段的延迟暂停打断。
 */
function compositeSize({ width, height }: DOMRectReadOnly) {
  const side = Math.max(width, height);
  if (!side) return 320; // 布局尚未就绪时沿用原分辨率。
  // 小图至少保留素材一半的边长，超过原片分辨率只会增加逐帧读回开销。
  return Math.min(512, Math.max(256, Math.ceil(side * (window.devicePixelRatio || 1))));
}

function drawStacked(video: HTMLVideoElement, canvas: HTMLCanvasElement, scratch: HTMLCanvasElement, size: number) {
  const ctx = canvas.getContext("2d");
  const sctx = scratch.getContext("2d", { willReadFrequently: true });
  if (!ctx || !sctx || video.readyState < 2 || !video.videoWidth) return false;
  if (scratch.width !== size || scratch.height !== size * 2) {
    scratch.width = size;
    scratch.height = size * 2;
  }
  // WebView 在两次 drawImage 之间可能推进视频帧。一次读回整张叠加图，
  // 确保快速挥手时颜色和透明蒙版始终来自同一帧。
  sctx.drawImage(video, 0, 0, size, size * 2);
  const pixels = sctx.getImageData(0, 0, size, size * 2);
  const data = pixels.data;
  const offset = size * size * 4;
  for (let i = 0; i < offset; i += 4) data[i + 3] = data[i + offset];
  // 改写尺寸会清空画布，只在新帧就绪后调整本次写入的缓冲区。
  if (canvas.width !== size || canvas.height !== size) {
    canvas.width = canvas.height = size;
  }
  ctx.putImageData(pixels, 0, 0, 0, 0, size, size);
  return true;
}

type Props = { src: string; loop: boolean; clipKey: string; onEnded?: () => void };

export default function PetVideo({ still, ...clip }: Props & { still: boolean }) {
  // 安静陪伴、减动效和隐藏窗口都不需要加载视频或保留逐帧回调。
  return still ? <Poster /> : <Player {...clip} />;
}

function Poster() {
  return <img className="pet-video-canvas" src={body} alt="" draggable={false} />;
}

function Player({ src, loop, clipKey, onEnded }: Props) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const canvases = useRef<(HTMLCanvasElement | null)[]>([]);
  const current = useRef(-1);
  const [front, setFront] = useState(-1);

  useEffect(() => {
    const video = videoRef.current!;
    const next = current.current === 0 ? 1 : 0;
    const canvas = canvases.current[next]!;
    const scratch = document.createElement("canvas");
    let size: number | undefined;
    let frame: number | undefined;
    let stopped = false;
    const nativeFrames = typeof video.requestVideoFrameCallback === "function";
    function resize(rect: DOMRectReadOnly) {
      const target = compositeSize(rect);
      if (target === size) return;
      size = target;
      // 播放中复用下一帧；播完的预览没有下一帧，需重绘末帧。
      if (video.ended) paint();
    }
    const measure = () => resize(canvas.getBoundingClientRect());
    const observer = typeof ResizeObserver === "undefined" ? null
      : new ResizeObserver(([entry]) => resize(entry.contentRect));
    observer?.observe(canvas);
    // 跨屏时 CSS 尺寸可能不变，每次倍率变化后重新监听当前倍率。
    let resolution: MediaQueryList | undefined;
    function watchResolution() {
      resolution = window.matchMedia?.(`(resolution: ${window.devicePixelRatio}dppx)`);
      resolution?.addEventListener("change", onResolutionChange, { once: true });
    }
    function onResolutionChange() {
      watchResolution();
      measure();
    }
    watchResolution();
    if (!observer || !resolution) window.addEventListener("resize", measure);
    const stop = () => {
      if (stopped) return;
      stopped = true;
      observer?.disconnect();
      window.removeEventListener("resize", measure);
      resolution?.removeEventListener("change", onResolutionChange);
      if (frame !== undefined) {
        if (nativeFrames) video.cancelVideoFrameCallback(frame);
        else cancelAnimationFrame(frame);
      }
      if (!video.paused) video.pause();
    };
    const fail = () => {
      if (stopped) return;
      stop();
      current.current = -1;
      setFront(-1);
    };
    function paint() {
      if (stopped || video.readyState < 2) return;
      try {
        size ??= compositeSize(canvas.getBoundingClientRect());
        if (!drawStacked(video, canvas, scratch, size)) return fail();
      } catch {
        return fail();
      }
      if (current.current !== next) {
        // 交叉淡化时旧帧仍然可见，两层各自保留对应动作的窄栏缩放。
        canvas.dataset.clip = clipKey;
        current.current = next;
        setFront(next);
      }
    }
    // 视频只有 24fps，高刷新率屏幕无需每个显示帧都读回透明通道。
    function tick() {
      if (stopped || video.ended) return;
      paint();
      if (!stopped) frame = nativeFrames ? video.requestVideoFrameCallback(tick) : requestAnimationFrame(tick);
    }
    function start() {
      paint();
      if (stopped) return;
      void video.play().then(tick, fail);
    }
    video.addEventListener("error", fail);
    video.addEventListener("ended", paint);
    if (video.error) fail();
    else if (video.readyState >= 3) start();
    else video.addEventListener("canplay", start, { once: true });
    return () => {
      video.removeEventListener("canplay", start);
      video.removeEventListener("error", fail);
      video.removeEventListener("ended", paint);
      stop();
    };
  }, [src, clipKey]);

  return <>
    {front < 0 && <Poster />}
    <video key={clipKey} ref={videoRef} src={src} muted playsInline loop={loop} onEnded={onEnded} preload="auto" hidden />
    {[0, 1].map(i => <canvas key={i} ref={el => { canvases.current[i] = el; }}
      className="pet-video-slot pet-video-canvas"
      data-front={i === front || undefined} style={{ opacity: i === front ? 1 : 0 }} />)}
  </>;
}
