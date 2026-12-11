import { Component, type ErrorInfo, type ReactNode } from "react";
import { api } from "./api";

interface Props {
  children: ReactNode;
}

interface State {
  error: Error | null;
}

/**
 * 渲染异常兜底。
 *
 * 现状问题：React 18 里未捕获的渲染异常会**卸载整棵组件树**，用户看到的是纯白
 * 一片，没有任何提示，也不知道该做什么——只能去任务管理器结束进程再打开。
 *
 * 这里把异常拦住，给一个能读懂的页面，并把错误写入后端日志（release 版没有
 * 控制台，不落盘等于丢失现场）。
 */
export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    // 上报失败不能反过来影响界面：日志服务挂了也要能看到兜底页
    api
      .logFrontendError(error.message || String(error), info.componentStack ?? "")
      .catch(() => {
        /* 上报通道本身不可用，忽略 */
      });
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;

    return (
      <div className="crash-screen">
        <div className="crash-card">
          <h1>界面出错了</h1>
          <p className="crash-lead">
            定时任务仍会在后台按计划执行，这个错误只影响当前界面的显示。
          </p>
          <pre className="crash-detail">{error.message || String(error)}</pre>
          <div className="crash-actions">
            <button
              className="btn btn-primary"
              onClick={() => this.setState({ error: null })}
            >
              重试
            </button>
            <button className="btn btn-ghost" onClick={() => window.location.reload()}>
              重新加载
            </button>
          </div>
          <p className="crash-hint">
            反复出现请打开日志文件（托盘菜单 → 打开日志）反馈。
          </p>
        </div>
      </div>
    );
  }
}