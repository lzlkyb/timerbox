import type { ReactNode } from "react";
import type { LucideIcon } from "lucide-react";
import type { SettingsLocation } from "../SettingsDirectory";

interface Props {
  name?: SettingsLocation["target"];
  icon: LucideIcon;
  title: string;
  htmlFor?: string;
  hint?: ReactNode;
  hidden?: boolean;
  children: ReactNode;
}

export default function SettingRow({ name, icon: Icon, title, htmlFor, hint, hidden, children }: Props) {
  return <div className="setting-row" data-setting={name} hidden={hidden}>
    <div className="setting-label">
      <Icon size={18} strokeWidth={1.8} aria-hidden="true" />
      <div>
        {htmlFor ? <label htmlFor={htmlFor}>{title}</label> : <strong>{title}</strong>}
        {hint && <p id={htmlFor ? htmlFor + "-hint" : undefined}>{hint}</p>}
      </div>
    </div>
    <div className="setting-controls">{children}</div>
  </div>;
}
