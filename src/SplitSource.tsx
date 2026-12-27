import {useEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Database,FolderOpen,LoaderCircle,Plus,RefreshCw,ShieldCheck} from 'lucide-react'
import {Modal} from './Chrome'
import {basename,engine,isSplitSource,num,splitStamp,type Root,type Stats} from './data'
import {splitPick} from './splitApi'
import {useEvent} from './useDesk'

export type OpenSplitSource=(db?:string,after?:()=>void)=>void
type Sources={dbId:string;roots:(Root&{rows:number})[]}
type Progress={done:number;total:number}
export const splitPathKey=(p:string)=>p.replaceAll('/','\\').toLowerCase()

// The split picker grants read access only. Do not mount, modify split.db,
// or pass a query folder to the split workbench to "link" the two desks.
export function SplitSourceDialog({library,initial,close,updated}:{
 library:string;initial?:string;close:()=>void;updated:(message:string)=>void
}){
 const active=localStorage.getItem('split.db')||''
 const [db,select]=useState(initial||active)
 const [sources,setSources]=useState<Sources>()
 const [error,fail]=useState('')
 const [busy,wait]=useState(false),[stopping,stop]=useState(false)
 const [progress,report]=useState<Progress>()
 const live=useRef(false)
 useEvent<Progress>('split-source-progress',p=>{if(busy)report(p)})
 useEffect(()=>{
  live.current=true
  engine<Sources>('workspaces').then(ws=>{
   if(!live.current)return
   if(!ws.dbId)throw Error('请重新打开查询资料库。')
   const roots=ws.roots.filter(isSplitSource)
   setSources({dbId:ws.dbId,roots})
   if(!initial&&!active&&roots.length===1)select(roots[0].path)
  }).catch(e=>{if(live.current)fail(String(e))})
  return ()=>{live.current=false}
 },[])
 const current=sources?.roots.find(s=>splitPathKey(s.path)===splitPathKey(db))
 function pick(path:string){fail('');select(path)}
 async function browse(){
  try{
   const [path]=await splitPick('lookup')
   if(path)pick(path)
  }catch(e){fail(String(e))}
 }
 async function save(){
  if(busy||!db||!sources?.dbId||current?.enabled===false)return
  wait(true);fail('');report(undefined);stop(false)
  try{
   const stats=await invoke<Stats>('index_split_source',{db,dbId:sources.dbId})
   // The picker can return another path to an existing source. Only the
   // engine can establish whether the newly published workspace was reused.
   const saved=stats.roots.find(r=>r.splitSource&&r.path===db)
   const refreshed=sources.roots.some(r=>r.id===saved?.id)
   if(live.current)updated((refreshed?'已刷新':'已加入')+'只读快照 · '+basename(db)+'。可在工作表树中勾选来源，或进入左右联查。')
  }catch(e){fail(String(e))}
  finally{wait(false)}
 }
 async function cancel(){
  stop(true)
  try{await invoke('cancel_split_source')}catch(e){fail(String(e));stop(false)}
 }
 return <Modal title="拆分库（只读）" close={close} busy={busy}>
  <div className="stack split-source">
   <div className="line">
    <Database/><strong className="grow">{active&&splitPathKey(active)===splitPathKey(db)?'当前拆分库':'来源拆分库'}</strong>
    {active&&splitPathKey(active)!==splitPathKey(db)&&<button disabled={busy||!sources} onClick={()=>pick(active)}>用当前拆分库</button>}
    <button disabled={busy||!sources} onClick={browse}><FolderOpen/>选择库</button>
   </div>
   <div className="path">{db||'请选择拆分工具的 .duckdb 文件'}</div>
   {!!sources?.roots.length&&<select aria-label="选择已加入的拆分库" disabled={busy} value={current?.path??''} onChange={e=>pick(e.target.value)}>
    <option value="" disabled>已加入 {sources.roots.length} 个拆分库，可选择刷新</option>
    {sources.roots.map(r=><option key={r.id} value={r.path}>{r.enabled===false?'已停用 · ':''}{r.path}</option>)}
   </select>}
   {current&&<small>上次快照　{splitStamp(current.lastScanMs)} · {num(current.rows)} 行</small>}
   <div className="line"><ShieldCheck className="accent"/><strong>只读复制正式明细到查询资料库</strong></div>
   <div className="path">{library}</div>
   <p>全部明细会持久保存在本机，供搜索、左右联查和批量比对使用。不会回写拆分库、切换拆分目标或将查询表格加入拆分。</p>
   <p>快照仅手动更新。可在「来源与表头」中刷新、停用或移除。{current?'刷新会替换上次快照，请先保存需要的比对结果。':'同一拆分库再次加入时会替换上次快照。'}</p>
   {current?.enabled===false&&<p className="warn">此来源已停用，请先在「来源与表头」中启用。</p>}
   {busy&&<div className="stack" role="status">
    <div className="line"><LoaderCircle className="spin"/>{stopping?'正在取消…':progress?.total?'正在建立快照　'+num(progress.done)+' / '+num(progress.total)+' 行':'正在读取拆分库…'}</div>
    <progress max={progress?.total||1} value={progress?.total?progress.done:undefined}/>
   </div>}
   {error&&<p className="error" role="alert">{error}</p>}
   <div className="buttons">
    {busy?<button disabled={stopping} onClick={cancel}>取消任务</button>:<>
     <button onClick={close}>取消</button>
     <button className="primary" disabled={!db||!sources?.dbId||current?.enabled===false} onClick={save}>
      {current?<><RefreshCw/>刷新快照</>:<><Plus/>加入查询来源</>}
     </button>
    </>}
   </div>
  </div>
 </Modal>
}
