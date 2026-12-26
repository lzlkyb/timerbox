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
const SIZE = 320; // 舞台最大显示约 158px，按两倍屏合成。

function drawStacked(video: HTMLVideoElement, canvas: HTMLCanvasElement, scratch: HTMLCanvasElement) {
  const ctx = canvas.getContext("2d");
  const sctx = scratch.getContext("2d", { willReadFrequently: true });
  if (!ctx || !sctx || video.readyState < 2 || !video.videoWidth) return false;
  // WebView 在两次 drawImage 之间可能推进视频帧。一次读回整张叠加图，
  // 确保快速挥手时颜色和透明蒙版始终来自同一帧。
  sctx.drawImage(video, 0, 0, SIZE, SIZE * 2);
  const pixels = sctx.getImageData(0, 0, SIZE, SIZE * 2);
  const data = pixels.data;
  const offset = SIZE * SIZE * 4;
  for (let i = 0; i < offset; i += 4) data[i + 3] = data[i + offset];
  ctx.putImageData(pixels, 0, 0, 0, 0, SIZE, SIZE);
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
    scratch.width = SIZE;
    scratch.height = SIZE * 2;
    let frame: number | undefined;
    let stopped = false;
    const nativeFrames = typeof video.requestVideoFrameCallback === "function";
    const stop = () => {
      stopped = true;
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
        if (!drawStacked(video, canvas, scratch)) return fail();
      } catch {
        return fail();
      }
      if (current.current !== next) {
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
      width={SIZE} height={SIZE} className="pet-video-slot pet-video-canvas"
      data-front={i === front || undefined} style={{ opacity: i === front ? 1 : 0 }} />)}
  </>;
}
