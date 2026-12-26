import {lazy,Suspense,useEffect,useRef,useState,type ReactNode} from 'react'
import {ArrowLeft,ArrowRight,Check,Copy,Database,FileSearch,FolderOpen,LoaderCircle,Search,Sheet,ShieldCheck,SplitSquareHorizontal} from 'lucide-react'
import {Brand,Modal} from './Chrome'
import {copyTable,copyText,num} from './data'
import {ColumnSizer,fitWidth,useColumnWidths} from './ColumnSizer'
import {split,splitPick,type SplitLookup} from './splitApi'
import {useEvent} from './useDesk'
import './Desktops.css'
import {BetaUpdates} from './BetaUpdates'
import type {OpenSplitSource} from './SplitSource'

const SplitDesk=lazy(()=>import('./SplitDesk').then(m=>({default:m.SplitDesk})))
const modeKey='eqs.lastDesk'
export function Desktops({children,addSource,folders}:{folders:string[];children:ReactNode;addSource?:OpenSplitSource}){
 const [splitting,setMode]=useState(()=>localStorage.getItem(modeKey)==='split')
 const [started,start]=useState({query:!splitting,split:splitting})
 const [lookup,show]=useState(false)
 const [working,status]=useState('')
 const query=useRef<HTMLDivElement>(null)
 useEvent('library-locked',()=>show(false))
 useEffect(()=>{
  const change=(e:Event)=>status((e as CustomEvent<string>).detail)
  window.addEventListener('split-busy',change)
  return ()=>window.removeEventListener('split-busy',change)
 },[])
 function switchMode(next:boolean){
  start(p=>({...p,[next?'split':'query']:true}))
  setMode(next)
  localStorage.setItem(modeKey,next?'split':'query')
 }
 return <>
  <nav className="desk-switch" aria-label="工作台切换">
   <Brand/>
   <button aria-pressed={!splitting} onClick={()=>switchMode(false)}><Search/>快速查询</button>
   <button aria-pressed={splitting} onClick={()=>switchMode(true)}><SplitSquareHorizontal/>数据拆分{working&&<LoaderCircle className="spin"/>}</button>
   <div className="grow"/>
   {!splitting&&working&&<small className="clip" role="status">拆分工作台 · {working}</small>}
   {splitting?<small className="line"><ShieldCheck/>仅处理本工作台正式导入的数据</small>:
    <button className="warehouse-link" title="临时查阅，或将只读快照加入快速查询" onClick={()=>show(true)}><FileSearch/>只读查拆分库</button>}
   <BetaUpdates working={!!working}/>
  </nav>
  <div ref={query} hidden={splitting} className="query-host">{started.query&&children}</div>
  <div hidden={!splitting} className="split-host">{started.split&&<Suspense fallback={<div className="center"><LoaderCircle className="spin"/>正在加载拆分工作台</div>}><SplitDesk folders={folders}/></Suspense>}</div>
  {lookup&&<ReadWarehouse addSource={addSource} close={()=>show(false)} initial={query.current?.querySelector<HTMLInputElement>('input[aria-label="搜索表格"]')?.value||''}/>}
 </>
}

// A temporary, read-only view. Never use the split desk's writable "info"
// mount to preview another database. No results or keywords enter either store.
function ReadWarehouse({close,initial,addSource}:{close:()=>void,initial:string,addSource?:OpenSplitSource}){
 const active=localStorage.getItem('split.db')||''
 const [db,setDb]=useState(active),[term,type]=useState(initial),[field,select]=useState('')
 const [data,set]=useState<SplitLookup>(),[busy,wait]=useState(false)
 const [offset,at]=useState(0),[error,fail]=useState(''),[notice,tell]=useState('')
 const [preview,resize]=useState<{name:string,w:number}>()
 const [widths,adjust,reset]=useColumnWidths('split-readonly',data?.fields??[])
 const grid=useRef<HTMLDivElement>(null)
 const [checked,mark]=useState<number[]>([])
 const pageSize=100
 const [last,setLast]=useState<{term:string,field:string}>()
 const dirty=last&&(last.term!==term||last.field!==field)
 async function browse(){
  try{
   const [path]=await splitPick('lookup')
   if(path)changeDb(path)
  }catch(e){fail(String(e))}
 }
 function changeDb(path:string){
  setDb(path);set(undefined);setLast(undefined);mark([]);at(0);select('');fail('');tell('')
 }
 async function run(start=0){
  if(!db||busy)return
  wait(true);fail('');mark([]);tell('')
  try{
   const page=await split<SplitLookup>('lookup',{db,field,q:term.trim(),offset:start,limit:pageSize})
   setLast({term,field});set(page);at(start)
   grid.current?.scrollTo(0,0)
  }catch(e){fail(String(e));set(undefined);select('')}
  finally{wait(false)}
 }
 async function copy(text?:string){
  if(!data)return
  try{
   if(text!==undefined){
    if(!text)return
    await copyText(text);tell('已复制单元格')
   }else{
    const rows=checked.length?data.rows.filter((_,i)=>checked.includes(i)):data.rows
    await copyTable({headers:data.fields,rows});tell('已复制 '+num(rows.length)+' 行及表头')
   }
  }catch(e){fail(String(e))}
 }
 const size=(h:string)=>preview?.name===h?preview.w:widths[h]??(/^(年|月|日)$/.test(h)?80:150)
 return <Modal title="只读查拆分库" wide close={close}>
  <div className="warehouse-reader stack">
   <div className="line">
    <Database/><strong className="clip grow" title={db}>{db||'选择原拆分工具的 .duckdb 文件'}</strong>
    {db!==active&&active&&<button disabled={busy} onClick={()=>changeDb(active)}>用当前拆分库</button>}
    <button disabled={busy} onClick={browse}><FolderOpen/>临时选择库</button>
    {addSource&&<button disabled={busy||!db} title="确认后将全部明细的快照存入当前查询资料库" onClick={()=>addSource(db,close)}><Database/>加入查询来源</button>}
   </div>
   <p>仅临时查阅正式明细，关闭即清除本页。{addSource?'需要和其他表联查或批量比对时，可另行确认加入只读快照。':'打开查询资料库后，可加入只读快照进行联查。'}</p>
   <form className="line" onSubmit={e=>{e.preventDefault();void run()}}>
    <select aria-label="拆分库查询字段" value={field} disabled={busy} onChange={e=>select(e.target.value)}>
     <option value="">全部字段</option>
     {data?.fields.map(h=><option key={h}>{h}</option>)}
    </select>
    <input className="txt grow" data-initial-focus value={term} disabled={busy} onChange={e=>type(e.target.value)} placeholder="输入客户或编号，留空浏览全部明细" aria-label="拆分库关键词"/>
    <button className="primary" disabled={busy||!db}>{busy?<LoaderCircle className="spin"/>:<Search/>}{busy?'正在查询':'查询'}</button>
   </form>
   {error&&<p className="error" role="alert">{error}</p>}
   {data&&!busy&&!dirty?<>
    <div className="line">
     <strong>{num(data.total)} 行</strong>
     <small className="grow" role="status">{notice||'单击复制原值 · 拖动表头右边缘调宽'}</small>
     <button className="bare" onClick={reset}>恢复列宽</button>
     <button onClick={()=>copy()} disabled={!data.rows.length}><Copy/>{checked.length?'复制勾选的 '+checked.length+' 行':'复制本页'}</button>
    </div>
    <div className="reader-grid" ref={grid}>
     {data.fields.length?<table style={{width:48+data.fields.reduce((n,h)=>n+size(h),0)}}>
      <colgroup><col style={{width:48}}/>{data.fields.map(h=><col key={h} style={{width:size(h)}}/>)}</colgroup>
      <thead><tr><th><input type="checkbox" aria-label="全选本页" checked={!!data.rows.length&&checked.length===data.rows.length} onChange={e=>mark(e.target.checked?data.rows.map((_,i)=>i):[])}/></th>
       {data.fields.map((h,i)=><th key={h} title={h}>{h}
        <ColumnSizer name={h} width={size(h)} onChange={w=>adjust(h,w)} onPreview={w=>resize(w?{name:h,w}:undefined)}
         onFit={()=>adjust(h,fitWidth(h,data.rows.map(r=>r[i]),34))}/>
       </th>)}</tr></thead>
      <tbody>{data.rows.map((r,i)=><tr key={i}><td><input type="checkbox" aria-label={'勾选第 '+(offset+i+1)+' 行'} checked={checked.includes(i)} onChange={e=>mark(e.target.checked?[...checked,i]:checked.filter(k=>k!==i))}/></td>
       {r.map((v,j)=><td key={j}><button title={v} disabled={!v} onClick={()=>copy(v)}>{v}</button></td>)}</tr>)}</tbody>
     </table>:null}
     {!data.rows.length&&<p>{!data.fields.length?'该库还没有明细。':'未找到匹配行，请检查关键词或切换字段。'}</p>}
    </div>
    <div className="line">
     <small className="grow line"><Check/>只读 · 结果不加入查询索引</small>
     <button disabled={!offset} onClick={()=>run(offset-pageSize)}><ArrowLeft/>上一页</button>
     <span>{data.total?num(offset+1)+'–'+num(offset+data.rows.length):'0'} / {num(data.total)}</span>
     <button disabled={offset+data.rows.length>=data.total} onClick={()=>run(offset+pageSize)}>下一页<ArrowRight/></button>
    </div>
   </>:busy?<p role="status">正在读取拆分库，其他查询资料不参与本次检索。</p>:dirty?<p>条件已修改，按 Enter 重新查询。</p>:null}
  </div>
 </Modal>
}
