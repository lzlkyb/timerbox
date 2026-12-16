// Preview builds never invoke native commands or open real account websites.
export const invoke = async () => { throw new Error('当前为交互设计稿，此操作需要在正式软件中完成'); };
export const openUrl = invoke;
export const listen = async () => () => {};
export const getCurrentWindow = () => ({});
export const isTauri = () => false;

