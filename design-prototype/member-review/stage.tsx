import '../../src/tokens.css';
import {createRoot} from 'react-dom/client';
import {ErrorBoundary} from '../../src/ErrorBoundary';
import App from '../../src/App';
import {setup} from './demo';
import './club.css';

for (const key of ['localStorage','sessionStorage']) {
  const data=new Map<string,string>();
  Object.defineProperty(window,key,{value:{getItem:(k:string)=>data.get(k)??null,setItem:(k:string,v:string)=>data.set(k,String(v)),removeItem:(k:string)=>data.delete(k),clear:()=>data.clear(),key:(i:number)=>[...data.keys()][i]??null,get length(){return data.size}}});
}
const scene=Number(document.documentElement.dataset.scene ?? new URLSearchParams(location.search).get("scene") ?? 0);
setup(scene);
// Free 和过期用户没有侧栏徽标，复用云端中心的真实入口。
let openCloud=scene===1||scene===7;
const observer = new MutationObserver(()=>{
  if(openCloud){
    const cloud=document.querySelector<HTMLButtonElement>('.cloud-entry');
    if(cloud){openCloud=false;cloud.click()}
    return;
  }
  const entry = document.querySelector<HTMLButtonElement>('.cloud-tier-entry') ??
    Array.from(document.querySelectorAll('button')).find(b=>b.textContent?.trim().startsWith('会员中心'));
  if(entry){observer.disconnect();entry.click()}
});
observer.observe(document.body,{subtree:true,childList:true});
createRoot(document.getElementById('root')!).render(<ErrorBoundary><App/></ErrorBoundary>);
