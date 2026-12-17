import { Eye, EyeOff } from "lucide-react";
import type { InputHTMLAttributes, Ref } from "react";

interface Props extends Omit<InputHTMLAttributes<HTMLInputElement>, "type"> {
  ref?: Ref<HTMLInputElement>;
  visible: boolean;
  onToggle: () => void;
  /** 不需要显隐按钮时（例如普通登录密码）隐藏右侧按钮 */
  showToggle?: boolean;
  toggleDisabled?: boolean;
  wrapperClassName?: string;
  inputClassName?: string;
  toggleClassName?: string;
}

/** 统一的密码输入框：右侧带显隐按钮，桌面与移动端共用一套行为 */
export default function PasswordField({
  ref,
  visible,
  onToggle,
  showToggle = true,
  toggleDisabled = false,
  wrapperClassName = "",
  inputClassName = "",
  toggleClassName = "",
  ...input
}: Props) {
  return (
    <span className={"password-field " + wrapperClassName}>
      <input ref={ref} {...input} type={visible ? "text" : "password"} className={inputClassName} />
      {showToggle && (
        <button
          type="button"
          className={"password-toggle " + toggleClassName}
          aria-label={visible ? "隐藏密码" : "显示密码"}
          aria-pressed={visible}
          disabled={toggleDisabled}
          onClick={onToggle}
        >
          {visible ? <EyeOff size={16} aria-hidden="true" /> : <Eye size={16} aria-hidden="true" />}
        </button>
      )}
    </span>
  );
}
