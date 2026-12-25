import { Check, ChevronDown, Globe } from "lucide-react";
import type { DailySite } from "../../api";
import SiteLogo from "../../brand/SiteLogo";
import { siteBrand } from "../../brand/sites";

export const dailyPlatforms = {
  workbuddy: ["WorkBuddy", "浏览器登录"],
  "workbuddy-ai": ["WorkBuddy 国际版", "浏览器登录"],
  xingchi: ["星驰 API", "应用内授权"],
  minimax: ["MiniMax Code", "设备授权"],
  modelscope: ["魔搭 ModelScope", "访问令牌"],
  "agentrouter-claim": ["AgentRouter", "自动领取"],
  agentrouter: ["AgentRouter", "只核验到账"],
} satisfies Record<DailySite, [string, string]>;

export interface SiteChoice {
  id: string;
  label: string;
  note: string;
}

export function CreateLogo({ id }: { id: string }) {
  const brand = siteBrand(id);
  return brand ? <SiteLogo brand={brand} size="sm" /> : <Globe size={19} aria-hidden="true" />;
}

export function SiteButton({ site, onOpen, disabled }: { site: SiteChoice; disabled?: boolean; onOpen: () => void }) {
  return (
    <button type="button" className="create-selection" value={site.id} disabled={disabled} onClick={onOpen}>
      <CreateLogo id={site.id} />
      <strong className="checkin-value">{site.label}</strong>
      <small>{site.note}</small>
      <ChevronDown size={15} aria-hidden="true" />
    </button>
  );
}

export function CreateSitePicker({ options, current, onSelect }: {
  options: SiteChoice[];
  current: string;
  onSelect: (id: string) => void;
}) {
  return (
    <div className="create-options">
      {options.map(({ id, label, note }) => (
        <button type="button" key={id} value={id} aria-pressed={id === current} onClick={() => onSelect(id)}>
          <CreateLogo id={id} />
          <span>{label}<small>{note}</small></span>
          {id === current && <Check size={16} aria-hidden="true" />}
        </button>
      ))}
    </div>
  );
}
