import type { CSSProperties } from "react";
import type { SiteBrand } from "./sites";
import "./site-logo.css";

interface Props {
  brand: SiteBrand;
  /** md 与任务卡图块同尺寸（35px），sm 用于列表行，xs 用于资产标题 */
  size?: "md" | "sm" | "xs";
  className?: string;
}

/** 站点官方标识徽章：只做标识，不改变图片颜色与比例。 */
export default function SiteLogo({ brand, size = "md", className = "" }: Props) {
  const sizeClass = size === "md" ? "" : ` site-logo-${size}`;
  const ringClass = brand.ring ? " is-ring" : "";
  const style = brand.ring ? ({ "--site-logo-ring": brand.ring } as CSSProperties) : undefined;
  return (
    <span
      className={`site-logo${sizeClass}${ringClass}${className ? ` ${className}` : ""}`}
      style={style}
      aria-hidden="true"
    >
      <img src={brand.logo} alt="" draggable={false} />
    </span>
  );
}
