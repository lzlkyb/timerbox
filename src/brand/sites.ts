import workbuddy from "../assets/sites/workbuddy.svg?inline";
import xingchi from "../assets/sites/xingchi.svg?inline";
import newapi from "../assets/sites/newapi.png?inline";
import zepp from "../assets/sites/zepp.png?inline";
import seekai from "../assets/sites/seekai.png?inline";
import toter from "../assets/sites/toter.svg?inline";

/** 站点官方标识：图片已内联为 data URL，离线或单文件设计稿也能显示。 */
export interface SiteBrand {
  /** 内联后的图片地址 */
  logo: string;
  /**
   * 标识外圈的站点主色。AgentRouter 与简直了共用 New API 默认 logo，
   * 靠主色环区分，避免列表里两站看起来一模一样。
   */
  ring?: string;
}

const WORKBUDDY: SiteBrand = { logo: workbuddy };
const XINGCHI: SiteBrand = { logo: xingchi };
const AGENTROUTER: SiteBrand = { logo: newapi, ring: "#0064fa" };
const JIANZHILE: SiteBrand = { logo: newapi, ring: "#9e28b3" };
const ZEPP: SiteBrand = { logo: zepp };
const SEEKAI: SiteBrand = { logo: seekai };
const TOTER: SiteBrand = { logo: toter };

/**
 * 一个站点在界面里可能出现三种标识：日常签到 site、站点模板 id、回执里的
 * template_id / kind（如 `xingchi-checkin`）。这里统一登记，调用方不用判断来源。
 * 未登记的站点（AnyRouter、WONG、自行添加的模板）返回 null，回退到原有线条图标。
 */
const BRANDS: Record<string, SiteBrand> = {
  workbuddy: WORKBUDDY,
  "workbuddy-ai": WORKBUDDY,
  "workbuddy-checkin": WORKBUDDY,
  "workbuddy-ai-checkin": WORKBUDDY,
  xingchi: XINGCHI,
  "xingchi-checkin": XINGCHI,
  agentrouter: AGENTROUTER,
  "agentrouter-claim": AGENTROUTER,
  "agentrouter.daily-login": AGENTROUTER,
  "agentrouter-audit-checkin": AGENTROUTER,
  "agentrouter-claim-checkin": AGENTROUTER,
  jianzhile: JIANZHILE,
  "jianzhile.assisted": JIANZHILE,
  "jianzhile-checkin": JIANZHILE,
  zepp: ZEPP,
  "zepp-step": ZEPP,
  seekai: SEEKAI,
  "seekai.daily-checkin": SEEKAI,
  toter: TOTER,
};

/** 取站点官方标识；没有内置标识时返回 null，由调用方回退到线条图标。 */
export function siteBrand(id: string | null | undefined): SiteBrand | null {
  if (!id) return null;
  return BRANDS[id] ?? null;
}
