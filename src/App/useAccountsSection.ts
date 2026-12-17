import { useEffect, useState } from "react";
import { api, type Account, type AppConfig } from "../api";
import { accountEdit, type PendingEdits } from "../remoteMerge";
import { useTwoStep } from "../useTwoStep";
import type { Notify } from "./useToast";

interface Deps {
  cfg: AppConfig;
  setCfg: React.Dispatch<React.SetStateAction<AppConfig>>;
  unsaved: React.RefObject<PendingEdits>;
  notify: Notify;
  loadAll: () => Promise<void>;
}

/** 账号页：新增弹窗的草稿、密码单向下行、启用开关、移除 */
export function useAccountsSection({ cfg, setCfg, unsaved, notify, loadAll }: Deps) {
  const [newUser, setNewUser] = useState("");
  const [newPwd, setNewPwd] = useState("");
  const [showAdd, setShowAdd] = useState(false);
  /** 移除账号的两段式确认：会连同浏览器登录缓存一起清掉，不能一点就没 */
  const [confirmRemove, tapRemove] = useTwoStep<string>();

  // 有未提交的账号表单时告诉后端：关窗要「隐藏」而不是「销毁」。
  // 销毁能省下整个 WebView2 进程组（约 90MB），但会丢掉 DOM 状态 ——
  // 用户刚敲的邮箱和密码只在 React state 里，后端一无所知，丢了没法找回。
  // 弹窗打开期间保留打开的表单；只有用户主动关闭后，才不再为该草稿保留窗口。
  // 失败静默：后端未就绪时最坏退化成「关窗就销毁」，与改造前行为一致。
  useEffect(() => {
    const pending = showAdd && (newUser.trim() !== "" || newPwd !== "");
    api.setWindowDirty(pending).catch(() => {});
  }, [showAdd, newUser, newPwd]);

  function updateAccount(user: string, patch: Partial<Account>) {
    if (patch.password !== undefined) unsaved.current.add(accountEdit(user));
    setCfg((prev) => ({
      ...prev,
      accounts: prev.accounts.map((a) => (a.user === user ? { ...a, ...patch } : a)),
    }));
  }

  /** 密码单向下行：输入新值才提交，空值表示不修改。显式保存，保存结果返回给界面 */
  async function savePassword(user: string, password?: string): Promise<boolean> {
    const acc = cfg.accounts.find((a) => a.user === user);
    const value = password ?? acc?.password ?? "";
    if (!acc || !value) return false;
    // 密码存没存上，输入框都该回到「已保存」：重读配置时别再把它留住
    unsaved.current.delete(accountEdit(user));
    try {
      await api.setPassword(user, value);
      await loadAll();
      notify("密码已更新");
      return true;
    } catch (e) {
      notify(`密码保存失败: ${e}`, "error");
      await loadAll();
      return false;
    }
  }

  function closeAdd() {
    setShowAdd(false);
    // 主动关闭时不把已敲的密码留在 state 里，下次打开是干净的表单
    setNewUser("");
    setNewPwd("");
  }

  async function addAccount() {
    const u = newUser.trim();
    const p = newPwd;
    if (!u || !p) {
      notify("账号和密码不能为空", "error");
      return;
    }
    try {
      await api.addAccount(u, p);
      await loadAll();
      closeAdd();
      notify("账号已添加");
    } catch (e) {
      notify(`添加失败: ${e}`, "error");
    }
  }

  async function removeAccount(user: string) {
    const tap = tapRemove(user);
    if (tap === "arm") {
      notify("再点一次以确认移除该账号：它的登录缓存会一起清除");
      return;
    }
    if (tap === "ignored") return;
    try {
      await api.removeAccount(user);
      await loadAll();
      notify("账号已移除");
    } catch (e) {
      notify(`移除失败: ${e}`, "error");
    }
  }

  async function toggleAccount(user: string, enabled: boolean) {
    updateAccount(user, { enabled });
    try {
      await api.setAccountEnabled(user, enabled);
    } catch (e) {
      // 乐观更新失败必须回滚：否则界面显示「已停用」而磁盘仍是启用，
      // 用户以为关掉了，定时任务照跑。与 toggleAutostart 保持同一纪律。
      updateAccount(user, { enabled: !enabled });
      notify(`切换失败: ${e}`, "error");
    }
  }

  return {
    newUser,
    setNewUser,
    newPwd,
    setNewPwd,
    showAdd,
    setShowAdd,
    closeAdd,
    confirmRemove,
    updateAccount,
    savePassword,
    addAccount,
    removeAccount,
    toggleAccount,
  };
}
