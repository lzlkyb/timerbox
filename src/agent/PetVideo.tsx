import { useEffect, useRef, useState } from "react";

/**
 * 玥玥状态视频的双缓冲播放器。
 *
 * 素材是「叠加版」MP4：512×1024，上半是颜色、下半是 alpha 灰度。
 * WebM 透明通道在 macOS WKWebView 会被丢弃，所以不用它；普通 H.264
 * 双平台都能解，运行时用 canvas 把下半灰度转成 alpha 合成透明。
 *
 * 状态切换：新片段在闲置槽位加载，canplay 后 280ms 交叉淡化，
 * 旧片段淡出后暂停解码。still（免打扰/减动效/隐藏）时只画首帧。
 */
const SIZE = 320; // 舞台最大显示约 158px，320 够 2 倍屏，再大只是白耗解码
const FADE_MS = 280;

function playVideo(video: HTMLVideoElement) {
  try { void video.play()?.catch(() => {}); } catch { /* 解码器拒绝时保持首帧 */ }
}

type Slot = { src: string; loop: boolean; key: string };

function drawStacked(video: HTMLVideoElement, canvas: HTMLCanvasElement, scratch: HTMLCanvasElement) {
  const ctx = canvas.getContext("2d");
  const sctx = scratch.getContext("2d", { willReadFrequently: true });
  if (!ctx || !sctx || video.readyState < 2 || !video.videoWidth) return false;
  const half = video.videoHeight / 2;
  ctx.clearRect(0, 0, SIZE, SIZE);
  ctx.globalCompositeOperation = "source-over";
  ctx.drawImage(video, 0, 0, video.videoWidth, half, 0, 0, SIZE, SIZE);
  sctx.clearRect(0, 0, SIZE, SIZE);
  sctx.drawImage(video, 0, half, video.videoWidth, half, 0, 0, SIZE, SIZE);
  const alpha = sctx.getImageData(0, 0, SIZE, SIZE);
  const d = alpha.data;
  for (let i = 0; i < d.length; i += 4) d[i + 3] = d[i];
  sctx.putImageData(alpha, 0, 0);
  ctx.globalCompositeOperation = "destination-in";
  ctx.drawImage(scratch, 0, 0);
  ctx.globalCompositeOperation = "source-over";
  return true;
}

export default function PetVideo({ src, loop, clipKey, still }: { src: string; loop: boolean; clipKey: string; still: boolean }) {
  const [slots, setSlots] = useState<[Slot | null, Slot | null]>([{ src, loop, key: clipKey }, null]);
  const [front, setFront] = useState(0);
  const frontRef = useRef(0);
  const videoRefs = useRef<(HTMLVideoElement | null)[]>([null, null]);
  const canvasRefs = useRef<(HTMLCanvasElement | null)[]>([null, null]);
  const scratchRef = useRef<HTMLCanvasElement | null>(null);
  if (!scratchRef.current && typeof document !== "undefined") {
    scratchRef.current = document.createElement("canvas");
    scratchRef.current.width = SIZE;
    scratchRef.current.height = SIZE;
  }

  // 换片段：装进闲置槽位，canplay 后翻到前面交叉淡化
  useEffect(() => {
    setSlots((prev) => {
      const cur = prev[frontRef.current];
      if (cur && cur.src === src && cur.key === clipKey) return prev;
      const next: [Slot | null, Slot | null] = [...prev];
      next[1 - frontRef.current] = { src, loop, key: clipKey };
      return next;
    });
  }, [src, loop, clipKey]);

  useEffect(() => {
    let raf = 0;
    let fadeTimer: number | undefined;
    const tick = () => {
      const scratch = scratchRef.current;
      if (scratch) {
        for (let i = 0; i < 2; i++) {
          const video = videoRefs.current[i];
          const canvas = canvasRefs.current[i];
          if (video && canvas && !video.paused) drawStacked(video, canvas, scratch);
        }
      }
      raf = requestAnimationFrame(tick);
    };
    if (!still) raf = requestAnimationFrame(tick);
    return () => { cancelAnimationFrame(raf); window.clearTimeout(fadeTimer); };
  }, [still]);

  const handleCanPlay = (index: number) => {
    const video = videoRefs.current[index];
    const canvas = canvasRefs.current[index];
    const scratch = scratchRef.current;
    if (!video) return;
    if (still) {
      video.pause();
      if (canvas && scratch) drawStacked(video, canvas, scratch);
      if (index !== frontRef.current) { frontRef.current = index; setFront(index); }
      return;
    }
    if (index !== frontRef.current) {
      const old = videoRefs.current[frontRef.current];
      frontRef.current = index;
      setFront(index);
      playVideo(video);
      window.setTimeout(() => old?.pause(), FADE_MS + 40);
    } else if (video.paused && !video.ended) {
      playVideo(video);
    }
  };

  // still 切换：暂停全部解码，只留当前槽位首帧
  useEffect(() => {
    if (!still) {
      const video = videoRefs.current[frontRef.current];
      if (video && video.paused && !video.ended) playVideo(video);
      return;
    }
    videoRefs.current.forEach((video, i) => {
      if (!video) return;
      video.pause();
      const canvas = canvasRefs.current[i];
      const scratch = scratchRef.current;
      if (canvas && scratch && i === frontRef.current) drawStacked(video, canvas, scratch);
    });
  }, [still]);

  return <>
    {slots.map((slot, i) => slot && (
      <span key={i} className="pet-video-slot" data-front={i === front || undefined} style={{ opacity: i === front ? 1 : 0 }}>
        <video
          ref={(el) => { videoRefs.current[i] = el; }}
          src={slot.src}
          muted
          playsInline
          loop={slot.loop}
          preload="auto"
          onCanPlay={() => handleCanPlay(i)}
          onEnded={() => {
            // 一次性动作停在末帧：补画一帧后不再解码
            const video = videoRefs.current[i];
            const canvas = canvasRefs.current[i];
            const scratch = scratchRef.current;
            if (video && canvas && scratch) drawStacked(video, canvas, scratch);
          }}
          style={{ display: "none" }}
        />
        <canvas ref={(el) => { canvasRefs.current[i] = el; }} width={SIZE} height={SIZE} className="pet-video-canvas" />
      </span>
    ))}
  </>;
}
