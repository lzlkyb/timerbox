import { build } from 'vite';
import react from '@vitejs/plugin-react';
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
import { propose } from './proposal.mjs';
const dir = fileURLToPath(new URL('.',import.meta.url));
const root = resolve(dir, '../..');
const day = process.argv.includes('--day');
const editor = process.argv.includes('--editor') ? await import('../editor-review/inject.mjs') : null;
// 会员提案只替换会员展示层。客户端、图标、模拟命令与工作区对照稿共用同一构建入口。
const member = process.argv.includes('--member') ? await import('../member-review/preview.mjs') : null;
const read = file => readFileSync(resolve(dir,file),'utf8').replaceAll('\r','');
// 已确认的双栏对照稿保留为快照。正式客户端接入后，直接用生产组件和相同的演示后端验收。
const current = read("../../src/App.tsx").includes("./styles/workspace.css");
const memberCurrent = member && read('../../src/App/views/MembershipPart.tsx').includes('MembershipOverview');
const logo = 'data:image/svg+xml;base64,'+readFileSync(resolve(root,'public/timerbox.svg')).toString('base64');
// 只用应用测试的模拟后端，不加载测试运行器和 DOM 补丁。
function part(file, from, to) {
  const code = read('../../src/App.test/'+file+'.tsx');
  const a = code.indexOf(from), b=code.indexOf(to,a);
  if(a<0||b<0) throw Error('Fixture changed: '+from);
  return code.slice(a,b);
}
const fixture = [
  'import {defaultStepSettings} from "../../src/zeppPlan";',
  part('harness','export const tpl:', 'export let host:'),
  part('harness','export async function answer(', 'export function setupAppTest('),
  part('membership.test','function status(', 'function order(').replace('function status(', 'function member('),
  part('cloudAdmin.test','function adminOverview(', 'async function openCloudCenter('),
  'export { member, adminOverview };'
].join('\n');
const output = await build({configFile:false,root,publicDir:false,logLevel:'warn',
  plugins:[{name:'isolated-review',enforce:'pre',
    resolveId(id){
      if(id.startsWith('@tauri-apps/')) return resolve(dir,'native.ts');
      if(id==='review-fixtures') return resolve(dir,'fixture.ts');
      if(id==='review-ui') return resolve(dir,'Review.tsx');
    },
    load(id){
      if(id===resolve(dir,'fixture.ts')) return fixture;
      if(editor && id===resolve(dir,'native.ts')) return editor.native(read('native.ts'));
      if(member && id===resolve(dir,'native.ts')) return member.native(read('native.ts'));
    },
    transform(code,id){
      if(memberCurrent && id.endsWith('/member-review/stage.tsx')) return code.replace("import './club.css';", '');
      const name=id.replaceAll('\\','/').split('/src/')[1];
      if(!name || !name.endsWith('.tsx'))return;
      const source = code.replaceAll('\r','').replace(/\x60\$\{import\.meta\.env\.BASE_URL\}timerbox\.svg\x60|import\.meta\.env\.BASE_URL \+ "timerbox.svg"/g, JSON.stringify(logo));
      if(editor) return editor.inject(name,source);
      if(member && !memberCurrent && name==='App/views/MembershipPart.tsx') return member.inject(source);
      if((day || (current && !member)) && name==='App.tsx') return source.replace('}{service}', '}演示数据 · {service}');
      if(day && name==='App/views/Footprints.tsx') return source.replace('TimerBox  /  我的足迹','TimerBox  /  我的足迹（演示数据）');
      if(day && name==='ScheduleOverview.tsx') return source.replace('[replay, setReplay] = useState(false)', '[replay, setReplay] = useState(true)');
      return current ? source : propose(name, source);
    }},react()],
  define:{'process.env.NODE_ENV':'"production"'},
  build:{write:false,cssCodeSplit:false,lib:{entry:resolve(dir,member?'../member-review/stage.tsx':'stage.tsx'),name:'TimerBoxReview',formats:['iife']}}
});
const files=(Array.isArray(output)?output[0]:output).output;
const css=files.filter(f=>f.fileName.endsWith('.css')).map(f=>f.source).join('\n')+(current ? '' : '\n'+read('review.css'));
const js=files.find(f=>f.type==='chunk').code.replace(/<\/script/gi,'<\\/script');
const stage='<!doctype html><html lang="zh-CN" data-theme="light" data-review="new"><head><meta charset="utf-8"><style>'+css+'</style></head><body><div id="root"></div><script>'+js+'</script></body></html>';
if(editor){
  writeFileSync(resolve(dir,'../task-studio.html'),stage.replace('<head>', '<head><link rel="icon" href="'+logo+'"><title>TimerBox · 任务编辑器提案（演示数据）</title>'));
  console.log('Built task-studio.html');
}else if(day){
  writeFileSync(resolve(dir,'../day-review.html'),stage.replace('<head>', '<head><title>TimerBox · 执行回放（演示数据）</title>'));
  console.log('Built day-review.html');
}else if(memberCurrent){
  // 已确认的提案保留为快照，用相同场景验收生产组件。
  writeFileSync(resolve(root,'node_modules/.timer-member.html'),stage);
  console.log('Built node_modules/.timer-member.html');
}else if(member){
  writeFileSync(resolve(dir,'../member-review.html'),member.viewer(read('viewer.html'), stage));
  console.log('Built member-review.html');
}else if(current){
  writeFileSync(resolve(root, 'node_modules/.timer-current.html'), stage);
  console.log('Built node_modules/.timer-current.html');
}else{
  const shell=read('viewer.html').replace('/*FRAME*/',()=>JSON.stringify(stage).replaceAll('<','\\u003c'));
writeFileSync(resolve(dir,'../timerbox-review.html'),shell);
  console.log('Built timerbox-review.html',Math.round(shell.length/1024),'KB');
}
