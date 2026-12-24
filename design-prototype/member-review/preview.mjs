// node design-prototype/cc-review/build.mjs --member
function edit(code, from, to) {
  if (!code.includes(from)) throw Error('生产组件有改动，请重新检查会员预览入口：' + from);
  return code.replace(from, () => to);
}
export function native(code) {
  code = edit(code, '  membership.usage.cloud_tasks=dashboard.tasks.length;\n  membership.usage.cloud_accounts=dashboard.tasks.length;', '');
  return 'import {demoCommand} from "../member-review/demo";\n' + edit(code, '  sync();',
    '  sync();\n  const response = demoCommand(name, args);\n  if (response !== undefined) return structuredClone(response);');
}
export function inject(source) {
  const start = '      {inline && <>\n        <header className="page-head"';
  const end = '      {dialog?.kind === "pay" && (';
  source = edit(source, '  const [plans, setPlans]', '  const proposed = useProposed() && inline;\n  const [plans, setPlans]');
  source = edit(source,start, [
    '      {proposed ? <Club {...{status,plans,orders,history,tab,goTab,dialog,setDialog,buy,cancelOrder,',
    '        orderPaid,refreshAll,afterChange,openNotices,unread,busyKey,notify,header,returnTaskName,',
    '        onReturnTask,appeals,error,msg,source,effTier,expiredHint,expiryWillPause}} /> : <>',start].join('\n'));
  source = edit(source,end,'      </>}\n      {!proposed && dialog?.kind === "pay" && (');
  source = edit(source,'{dialog?.kind === "redeem" && (','{!proposed && dialog?.kind === "redeem" && (');
  return 'import Club,{useProposed} from "../../../design-prototype/member-review/Club";\n'+source;
}
export function viewer(shell,stage) {
  const cases = ['Plus 个人版','Free 首购','Starter 轻享版','Pro 畅享版','Max 专业版','注册赠送','即将到期','已过期','名额已满','历史永久会员','补偿到账'];
  const select = '<select id="scene" aria-label="演示场景">'+cases.map((label,i)=>'<option value="'+i+'">'+label+'</option>').join('')+'</select>';
  return shell.replaceAll('界面改版对照','会员中心设计对照').replace('界面对照','会员中心')
    .replace('<nav>',select+'<nav>').replace('优化版','升级版').replace('看改动','体验说明')
    .replace('<option value="1280','<option value="800,600">800 × 600</option><option value="1280')
    .replace(/<b>建议试一下[\s\S]*?<\/div><div id="msg"/, '<b>会员中心 · 演示数据</b><p>按住对比，可在当前页签查看原界面。切换演示场景会重置体验，右上角月亮可切换主题。</p><p>① 选择套餐与周期，模拟支付后查看身份卡和订单变化。</p><p>② 在兑换页填入演示码，查看有效期变化。</p><p>③ 查看邀请奖励与生效日期。离线链接仅供演示。</p><p>不连接线上服务，不会支付或更改真实会员。只使用演示码。</p></div><div id="msg"')
    .replace('win.srcdoc=stage;',"win.srcdoc=stage.replace('data-review=\"new\"','data-review=\"'+mode+'\" data-scene=\"'+$('#scene').value+'\"');")
    .replace('size.onchange=layout;',"$('#scene').onchange=reload;size.onchange=layout;")
    .replace('/*FRAME*/',()=>JSON.stringify(stage).replaceAll('<','\\u003c'));
}
