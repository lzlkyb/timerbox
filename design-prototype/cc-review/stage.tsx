import '../../src/tokens.css';
import {createRoot} from 'react-dom/client';
import App from '../../src/App';
import {ErrorBoundary} from '../../src/ErrorBoundary';
import {setReview} from './Review';
window.addEventListener('message',e=>{
  if(e.source!==parent)return;
  if(e.data==='old'||e.data==='new')setReview(e.data);
});
// 临时偏好仅在当前预览生效，重置后恢复默认主题、侧栏和演示状态。
for (const key of ['localStorage','sessionStorage']) {
  const data=new Map<string,string>();
  Object.defineProperty(window,key,{value:{getItem:(k:string)=>data.get(k)??null,setItem:(k:string,v:string)=>data.set(k,String(v)),removeItem:(k:string)=>data.delete(k),clear:()=>data.clear(),key:(i:number)=>[...data.keys()][i]??null,get length(){return data.size}}});
}
createRoot(document.getElementById('root')!).render(<ErrorBoundary><App/></ErrorBoundary>);
