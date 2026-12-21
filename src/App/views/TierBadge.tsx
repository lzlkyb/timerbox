import { CircleAlert, Cloud, Crown, Gem, Sparkles } from "lucide-react";
import { tierArt, type BadgeIcon, type MembershipBadge } from "./membershipModel";
import "./tier-badge.css";

/** 档位徽章图标的组件映射：纯函数只存图标名，渲染层在这里落到 lucide 图标。 */
const ICONS = {
  cloud: Cloud,
  crown: Crown,
  gem: Gem,
  sparkles: Sparkles,
  alert: CircleAlert,
} as const;

function BadgeIconGlyph({ name, size, strokeWidth = 2.7 }: { name: BadgeIcon; size: number; strokeWidth?: number }) {
  const Icon = ICONS[name];
  return <Icon size={size} strokeWidth={strokeWidth} aria-hidden="true" />;
}

interface Props {
  badge: MembershipBadge;
}

/**
 * 顶栏「云端」按钮里的档位徽章：图标外层套 .cloud-entry-icon 承载窄窗角标，
 * 按钮正文之后放 .cloud-tier 胶囊；未读红点仍由调用方排在徽章之后。
 * 窄窗口（< 980px）的胶囊降级成角标由 tier-badge.css 的媒体查询完成，不占布局宽度。
 */
export function CloudTierBadge({ badge }: Props) {
  const stroke = badge.tier === "max" ? 2.5 : 2.7;
  return (
    <>
      <span className="cloud-entry-icon">
        <Cloud size={15} aria-hidden="true" />
        <span className="cloud-tier-dot" data-tier={badge.tier} aria-hidden="true">
          {badge.icon ? <BadgeIconGlyph name={badge.icon} size={7} strokeWidth={2.8} /> : null}
        </span>
      </span>
      云端
      <span className="cloud-tier" data-tier={badge.tier}>
        {badge.icon ? <BadgeIconGlyph name={badge.icon} size={10} strokeWidth={stroke} /> : null}
        {badge.label}
      </span>
    </>
  );
}

/** 会员卡 36px 档位徽章方块：随档位换色换图标（历史档中性灰置灰）。 */
export function TierEmblem({ badge }: { badge: MembershipBadge }) {
  return (
    <span className="tier-emblem" data-tier={badge.tier} aria-hidden="true">
      <BadgeIconGlyph name={badge.emblem} size={18} strokeWidth={2} />
    </span>
  );
}

/**
 * 套餐比较里挂在档位标题旁的同款小胶囊。
 * 只看档位本身（不看是否到期）：在售档与历史档都拿到与顶栏一致的短名与图标；
 * 免费档不挂胶囊。
 */
export function TierChip({ tier }: { tier: string }) {
  if (tier === "free" || !TIER_KEYS.includes(tier)) return null;
  const art = tierArt(tier);
  const stroke = tier === "max" ? 2.5 : 2.7;
  return (
    <span className="cloud-tier membership-plan-tier" data-tier={tier} aria-hidden="true">
      {art.icon ? <BadgeIconGlyph name={art.icon} size={10} strokeWidth={stroke} /> : null}
      {art.label}
    </span>
  );
}

const TIER_KEYS = ["starter", "plus", "pro", "max", "legacy_pro", "legacy_invite"];
