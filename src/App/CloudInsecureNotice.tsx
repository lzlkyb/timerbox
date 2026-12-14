/**
 * 明文 http 云端地址的常驻警告。
 *
 * 之前后端只打一条控制台日志，界面完全看不出区别，用户填完 `http://` 后
 * 登录密码、设备令牌与站点 Cookie 照样裸传。这条把风险摆到用户眼前。
 */
export default function CloudInsecureNotice() {
  return (
    <p className="cloud-insecure" role="alert">
      当前服务器使用明文 http：登录密码、设备令牌与站点登录会话会在网络上明文传输。仅建议在可信内网调试时使用，请尽快改用 https。
    </p>
  );
}
