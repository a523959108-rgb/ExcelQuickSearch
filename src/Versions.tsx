import {invoke} from "@tauri-apps/api/core"
import {listen} from "@tauri-apps/api/event"
import {useState,useRef,useMemo,useEffect} from "react"
import {ArrowDown,ArrowUp,ArrowLeft,ChevronLeft,ChevronRight,GitCompareArrows,Copy,FileSpreadsheet,Clock3,X,Search,RefreshCw,ChevronDown,LockKeyhole} from "lucide-react"
import {useVirtualizer} from "@tanstack/react-virtual"
import {engine,num,distinct,copyTable,type SheetRef} from "./data"
import {VersionGrid,VersionTimelineButton,type VersionSource as Source,type VersionPage} from "./VersionGrid"
import "./Versions.css"

type Order="created"|"modified"|"manual"
type Plan={sources:Source[];order:Order;keys:string[]}
type Props={dbId:string;revision?:number;close:()=>void;scope?:SheetRef[]}
const labels={created:"本地创建时间",modified:"最后修改时间",manual:"手动顺序"}
const clock=new Intl.DateTimeFormat("zh-CN",{year:"numeric",month:"2-digit",day:"2-digit",hour:"2-digit",minute:"2-digit",second:"2-digit",hourCycle:"h23"})
const date=(ms:number|null)=>ms&&ms>0?clock.format(ms):"无法读取"
const id=({fileId,sheet,block}:Source)=>JSON.stringify([fileId,sheet,block])
const refs=(sources:Source[])=>sources.map(({fileId,sheet,block,memoryOnly})=>({fileId,sheet,block,memoryOnly}))
const directory=(s:Source)=>s.path.slice(0,-s.file.length)
const region=(s:Source)=>s.sheet+" · "+(s.range||s.block)+(s.hidden?" · 隐藏":"")
type Access=Pick<Props,"dbId"|"revision">&{session:string}
function workbooks(items:Source[]){
 const books=new Map<number,Source[]>()
 for(const s of items){
  const entries=books.get(s.fileId)
  if(entries)entries.push(s)
  else books.set(s.fileId,[s])
 }
 return books
}
const nameOrder=new Intl.Collator("zh-CN",{numeric:true,sensitivity:"base"})
function ordered(items:Source[],by:Order){
 if(by==="manual")return items
 const time=(s:Source)=>(by==="created"&&s.createdMs)||s.modifiedMs||Infinity
 return [...items].sort((a,b)=>time(a)-time(b)||nameOrder.compare(a.path,b.path)||nameOrder.compare(a.sheet,b.sheet))
}
function common(items:Source[]){
 if(!items.length)return []
 const fields=items.map(s=>new Set(s.headers))
 return items[0].headers.filter(h=>fields.every(set=>set.has(h)))
}
function recommend(items:Source[]){
 const all=common(items)
 const configured=items.find(s=>s.keyColumns?.length&&s.keyColumns.every(k=>all.includes(k)))
 if(configured)return configured.keyColumns
 const key=all.find(k=>/(合同|订单|项目|客户|产品|物料|员工|单据)(编号|编码|号|代码|id)$/i.test(k)||/^(id|编号|编码|序号)$/i.test(k))
 return key?[key]:[]
}
// Suggestions never join data without confirmation. Keep distinct folders and sheets apart.
function initial(items:Source[],scope?:SheetRef[]){
 items=items.filter(s=>!s.locked&&!s.hidden)
 const ids=new Set(scope?.map(s=>JSON.stringify([s.fileId,s.sheet])))
 const groups=new Map<string,Source[]>()
 for(const s of items){
  const stem=s.file.replace(/\.[^.]+$/,"").replace(/[\s_（(.-]*(?:v(?:er(?:sion)?)?|版本|副本)?[\s_.-]*\d+(?:[_.-]\d+)*[）)]?$/i,"")
  const key=JSON.stringify([s.path.slice(0,-s.file.length),stem||s.file,s.sheet])
  const list=groups.get(key)??[]
  if(!list.some(t=>t.fileId===s.fileId))list.push(s)
  groups.set(key,list)
 }
 const scoped=items.filter(s=>ids.has(JSON.stringify([s.fileId,s.sheet])))
 const suggested=[...groups.values()].filter(g=>g.length>=2&&g.length<=20)
 const chosen=scoped.length>1&&scoped.length<=20&&new Set(scoped.map(s=>s.fileId)).size===scoped.length?scoped:
  suggested.find(g=>g.some(s=>scoped.includes(s)))??(scoped.length?scoped.slice(0,1):suggested[0]??[])
 return ordered(chosen,"created")
}
function sameSheets(catalog:Source[],chosen:Source[]){
 const files=new Map<number,Map<string,Source[]>>()
 for(const f of chosen)files.set(f.fileId,new Map())
 for(const s of catalog){
  const group=files.get(s.fileId)
  if(group){
   if(!group.has(s.sheet))group.set(s.sheet,[])
   group.get(s.sheet)!.push(s)
  }
 }
 const list=new Map<string,Source[]>()
 if(!chosen.length||files.size!==chosen.length)return list
 for(const name of files.get(chosen[0].fileId)!.keys()){
  const blocks=chosen.map(s=>files.get(s.fileId)!.get(name))
  if(blocks.every(b=>b?.length===1))list.set(name,blocks.map(b=>b![0]))
 }
 return list
}
function SheetPicker({catalog,chosen,change}:{catalog:Source[];chosen:Source[];change:(list:Source[])=>void}){
 const sheets=useMemo(()=>sameSheets(catalog,chosen),[catalog,chosen])
 const current=chosen[0]?.sheet
 if(!sheets.size || chosen.length<2)return null
 const match=current&&chosen.every(s=>s.sheet===current)&&sheets.has(current)
 return <label>工作表<select aria-label="切换各版本的同名工作表" value={match?current:""} onChange={e=>change(sheets.get(e.target.value)!)}>
  {!match&&<option disabled value="">分别指定</option>}
  {[...sheets.keys()].map(n=><option key={n}>{n}</option>)}
 </select></label>
}
function Picker({catalog,initialPlan,scope,start,unlock,visible,toggleHidden}:{
 catalog:Source[];initialPlan?:Plan;scope?:SheetRef[];start:(plan:Plan)=>void
 unlock:(s:Source)=>Promise<Source[]>;visible:boolean;toggleHidden:()=>void
}){
 const [chosen,select]=useState(()=>initialPlan?.sources??initial(catalog,scope))
 const [keys,setKeys]=useState(()=>initialPlan?.keys??recommend(chosen))
 const [order,sort]=useState<Order>(initialPlan?.order??"created")
 const [needle,filter]=useState("")
 const [editing,expand]=useState<number>()
 const [pending,wait]=useState<number>()
 const [error,fail]=useState("")
 const [confirmed,confirm]=useState(()=>new Set(initialPlan?.sources.map(id)))
 const shown=useMemo(()=>catalog.filter(s=>!s.locked&&(visible||!s.hidden)),[catalog,visible])
 const books=useMemo(()=>workbooks(catalog.filter(s=>visible||!s.hidden)),[catalog,visible])
 const selected=useMemo(()=>new Set(chosen.map(s=>s.fileId)),[chosen])
 const candidates=useMemo(()=>{
  const q=needle.trim().toLowerCase()
  return [...books.values()].filter(entries=>!q||entries.some(s=>(s.path+" "+s.sheet+" "+s.block).toLowerCase().includes(q)))
 },[books,needle])
 const fields=useMemo(()=>common(chosen),[chosen])
 const list=useRef<HTMLDivElement>(null)
 const virtual=useVirtualizer({count:candidates.length,getScrollElement:()=>list.current,estimateSize:()=>80,overscan:8})
 useEffect(()=>{if(list.current)list.current.scrollTop=0},[needle])
 function choose(next:Source[],reset=false){
  select(ordered(next,order))
  if(reset||!chosen.length||keys.some(k=>!common(next).includes(k)))setKeys(recommend(next))
 }
 function move(i:number,dir:number){
  const next=[...chosen]
  next.splice(i+dir,0,...next.splice(i,1));sort("manual");select(next)
 }
 function add(entries:Source[]){
  const match=entries.find(t=>t.sheet===chosen[0]?.sheet)
  const source=match??entries[0]
  choose([...chosen,source])
  if(entries.length>1&&!match&&chosen.length)expand(source.fileId)
 }
 async function read(s:Source){
  wait(s.fileId);fail("")
  try{add(await unlock(s))}
  catch(e){fail(String(e))}
  finally{wait(undefined)}
 }
 const rows=chosen.reduce((a,s)=>a+(s.rows??0),0)
 const ambiguous=(s:Source)=>!confirmed.has(id(s))&&(books.get(s.fileId)?.filter(t=>t.sheet===s.sheet).length??0)>1
 const needsSelection=chosen.some(ambiguous)
 const different=new Set(chosen.map(s=>s.sheet)).size>1
 const protectedFiles=catalog.some(s=>s.locked||s.memoryOnly)
 return <>
  <div className="v-setup">
   <div className="v-source">
    <div className="line v-section"><strong className="grow">选择工作簿</strong><small>{books.size} 份文件 · 每个文件只列一次</small></div>
    <div className="line v-tools"><input className="txt grow" placeholder="查找文件、目录或工作表" aria-label="筛选可选版本" value={needle} onChange={e=>filter(e.target.value)}/></div>
    <div ref={list} className="v-list">
     {!candidates.length&&<p className="center">没有匹配的工作簿</p>}
     <div style={{height:virtual.getTotalSize(),position:"relative"}}>
      {virtual.getVirtualItems().map(v=>{
       const entries=candidates[v.index],s=entries[0],checked=selected.has(s.fileId)
       const n=distinct(entries.map(t=>t.sheet)).length
       const disabled=pending!==undefined||(!checked&&chosen.length>=20)
       return <div key={s.fileId} title={s.path} style={{top:v.start}} className={"v-book"+(checked?" v-checked":"")}>
        <label className="grow">
         {!s.locked?<input type="checkbox" aria-label={s.path} checked={checked} disabled={disabled}
           onChange={()=>checked?choose(chosen.filter(t=>t.fileId!==s.fileId)):add(entries)}/>:<LockKeyhole/>}
         <FileSpreadsheet/><div className="grow">
          <strong className="clip">{s.file}</strong>
          <small className="clip v-dir" dir="rtl"><bdi>{directory(s)}</bdi></small>
          <small className="clip">{s.locked?"已加密":(s.memoryOnly?"临时读取 · ":"")+n+" 张工作表"+(entries.length>n?" · "+entries.length+" 个表块":"")}　修改 {date(s.modifiedMs)}</small>
         </div>
        </label>
        {s.locked&&<button disabled={disabled} onClick={()=>read(s)}>{pending===s.fileId?"读取中…":"临时解锁"}</button>}
       </div>
      })}
     </div>
    </div>
    <div className="v-help">
     {catalog.some(s=>s.hidden)?<label><input type="checkbox" checked={visible} disabled={pending!==undefined}
      onChange={()=>{if(visible)choose(chosen.filter(s=>!s.hidden));toggleHidden()}}/>包含已索引的隐藏工作表</label>:
      <small>要对比普通文件中的隐藏工作表，请先在「修正表头与表块」中勾选「包含隐藏工作表」。</small>}
     {protectedFiles&&<small>加密 XLSX 由 Excel / WPS 只读打开。仅输入文件密码，用户名无需更改。每份最多 10 万个单元格、16 MB 文本。仅对比可见工作表，离开后清除。</small>}
     {error&&<p role="alert" className="error">{error}</p>}
    </div>
   </div>
   <div className="v-plan">
    <div className="line v-section">
     <strong>对比顺序 · {chosen.length} 份</strong>
     <button className="bare" disabled={!chosen.length||pending!==undefined} onClick={()=>choose([])}>清空</button>
     <div className="grow"/>
     <SheetPicker catalog={shown} chosen={chosen} change={v=>{expand(undefined);choose(v,true)}}/>
     <select aria-label="版本排序" value={order} onChange={e=>{const o=e.target.value as Order;sort(o);select(ordered(chosen,o))}}>
      {(["created","modified","manual"] as Order[]).map(o=><option value={o} key={o}>{labels[o]}</option>)}</select>
    </div>
    <div className="v-order grow">
     {!chosen.length&&<p className="center">从左侧选择 2 至 20 份工作簿，从旧到新逐次比较</p>}
     {chosen.map((s,i)=>{
      const entries=books.get(s.fileId)??[s]
      const expanded=editing===s.fileId
      return <div className="line" key={s.fileId}>
       <b>V{i+1}</b><div className="grow">
        <div className="clip" title={s.path}>{s.file}　<small>{directory(s)}</small></div>
        <small className="clip">创建　{date(s.createdMs)}　　修改　{date(s.modifiedMs)}</small>
        <button className={"bare v-switch"+(ambiguous(s)?" warn":"")} title={s.path+" · "+region(s)}
         aria-expanded={expanded} disabled={entries.length===1} onClick={()=>expand(expanded?undefined:s.fileId)}>
         <span className="clip">{ambiguous(s)?"请选择表块":region(s)+" · "+num(s.rows??0)+" 行"}</span>
         {entries.length>1&&<ChevronDown/>}
        </button>
        {expanded&&<div className="v-blocks">
         {entries.length>distinct(entries.map(t=>t.sheet)).length&&<small>同一工作表检测出多个独立区域，按单元格范围区分。</small>}
         {entries.map(t=><button key={id(t)} className={id(s)===id(t)&&!ambiguous(s)?"active":""} title={s.path+" · "+region(t)}
          onClick={()=>{confirm(new Set([...confirmed,id(t)]));expand(undefined);choose(chosen.map(f=>f.fileId===s.fileId?t:f),true)}}>
          <span className="clip">{region(t)}</span><small>{num(t.rows??0)} 行</small>
         </button>)}
        </div>}
       </div>
       <button className="icon" title="上移" disabled={!i} onClick={()=>move(i,-1)}><ArrowUp/></button>
       <button className="icon" title="下移" disabled={i===chosen.length-1} onClick={()=>move(i,1)}><ArrowDown/></button>
       <button className="icon" title="移除此版本" onClick={()=>choose(chosen.filter(t=>t.fileId!==s.fileId))}><X/></button>
      </div>
     })}
    </div>
    <p className={"v-tip"+(different||needsSelection?" warn":"")}>{needsSelection?"同一工作表包含多个表块，请点「请选择表块」核对范围。":different?"选中的工作表名称不同，请确认各文件的工作表和数据范围是否对应。":"点击工作表名可为每份文件单独选择工作表和表块。在线文档下载后可按本地创建时间排序，必要时用箭头调整。"}</p>
    <div className="v-align">
     <div className="line"><strong>按主字段对齐</strong><small>可组合多个字段</small><div className="grow"/>
      <button className="bare" onClick={()=>setKeys(recommend(chosen))}>推荐字段</button>
      <button className={"bare"+(!keys.length?" active":"")} onClick={()=>setKeys([])}>按行号</button></div>
     <div className="wrap">{fields.map(name=><label key={name}>
      <input type="checkbox" checked={keys.includes(name)} onChange={e=>setKeys(e.target.checked?[...keys,name]:keys.filter(k=>k!==name))}/>{name}</label>)}</div>
     {keys.length?<p>主字段为空或重复时，原记录会单独列为待核对。</p>:<p className="warn">当前按原表行号对齐。插行或调序可能造成误判。</p>}
    </div>
   </div>
  </div>
  <div className="line v-bottom">
   <small className="grow clip">{chosen.some(s=>s.memoryOnly)?"临时对比不入库、不提供复制，关闭后清除。":"同目录中名称相近的版本会自动预选。每份文件只读，原表保持不变。"}</small>
   <span className={rows>500000?"error":""}>{num(rows)} 行{rows>500000?" · 超过 50 万行上限":""}</span>
   <button className="primary" disabled={chosen.length<2||rows>500000||needsSelection||pending!==undefined} onClick={()=>start({sources:chosen,keys,order})}><GitCompareArrows/>开始对比</button>
  </div>
 </>
}

type Summary={page?:VersionPage;error?:string}
function summaryText(page:VersionPage,sources:Source[]){
 const {changes,added,removed,ambiguous}=page.stats
 const schema=sources.some(s=>s.headers.length!==page.headers.length)
 return [changes&&"改 "+num(changes)+" 次",added&&"新增 "+num(added),removed&&"删除 "+num(removed),
  schema&&"列有增删",ambiguous&&"待核对 "+num(ambiguous)].filter(Boolean).join(" · ")||"未变"
}
function Overview({dbId,revision,session,plans,active,open}:Access&{
 plans:Plan[];active:Plan;open:(p:Plan)=>void
}){
 const [results,set]=useState<Summary[]>([])
 useEffect(()=>{
  let live=true
  async function run(){
   for(const p of plans){
    if(!live)return
    try{
     const page=await engine<VersionPage>("versions",{dbId,revision,session,includeHidden:p.sources.some(s=>s.hidden),keys:p.keys,sources:refs(p.sources),limit:1,offset:0})
     if(live)set(a=>[...a,{page:{...page,rows:[]}}])
    }catch(e){if(live)set(a=>[...a,{error:String(e)}])}
   }
  }
  void run()
  return ()=>{live=false}
 },[dbId,revision,session,plans])
 return <div className="line v-overview" aria-label="同名工作表概览">
  <small>已检查 {results.length} / {plans.length}</small>
  {plans.map((p,i)=>{
   const {page,error}=results[i]??{},sheet=p.sources[0].sheet
   return <div className={p.sources.every((s,j)=>id(s)===id(active.sources[j]))?"current":""} key={sheet}>
    {page?<VersionTimelineButton page={page} sources={p.sources} orderBy={p.order} onClick={()=>open(p)}>
      <strong>{sheet}</strong> {summaryText(page,p.sources)}
      <small className="clip">按{p.keys.join(" + ")||"原表行号"}</small>
     </VersionTimelineButton>:<button className="bare" title={error} onClick={()=>open(p)}>{sheet} · {error?"检查失败":"等待检查"}</button>}
   </div>
  })}
 </div>
}

function Compare({dbId,revision,session,catalog,plan,edit,change}:Access&{
 catalog:Source[];plan:Plan;edit:()=>void;change:(p:Plan)=>void
}){
 const {keys,sources,order}=plan
 const [offset,move]=useState(0),[only,toggle]=useState(false)
 const [draft,type]=useState(""),[filter,search]=useState("")
 const [attempt,retry]=useState(0),[info,message]=useState("")
 const width=new Set(sources.flatMap(s=>s.headers)).size
 const limit=Math.max(1,Math.min(100,Math.floor(20000/Math.max(width,1)),Math.floor(1000000/(Math.max(width,1)*sources.length))))
 const privateData=sources.some(s=>s.memoryOnly)
 const request=useMemo(()=>({dbId,revision,session,includeHidden:sources.some(s=>s.hidden),sources:refs(sources),
  keys,offset,limit,filter,changesOnly:only}),[dbId,revision,session,plan,offset,limit,filter,only,attempt])
 const [response,set]=useState<{request:typeof request;page?:VersionPage;error?:string}>()
 const {page,error}=response?.request===request?response:{}
 // Keep the chosen key(s) when switching between compatible sheets. A new
 // schema gets a separate recommendation, shown alongside its summary.
 const [plans]=useState(()=>[...sameSheets(catalog,sources).values()].map(list=>{
  const fields=common(list)
  return {sources:list,order,keys:keys.every(k=>fields.includes(k))?keys:recommend(list)}
 }))
 const [overview,show]=useState(false)
 function switchPlan(next:Plan){move(0);search("");type("");change(next)}
 useEffect(()=>{
  let live=true
  message("")
  engine<VersionPage>("versions",request).then(page=>{
   if(live)set({request,page})
  }).catch(e=>{if(live)set({request,error:String(e)})})
  return ()=>{live=false}
 },[request])
 const stats=page?.stats
 async function copy(){
  if(!page||privateData)return
  const rows:string[][]=[]
  for(const row of page.rows)row.cells.forEach((c,i)=>{
   if(c.count)rows.push([row.key,page.headers[i],String(c.count),...c.values.map(v=>v??"（缺失）")])
  })
  try{
   await copyTable({headers:[keys.join(" + ")||"行号","字段","修改次数",...sources.map((s,i)=>"V"+(i+1)+" "+s.file)],rows})
   message("已复制 "+num(rows.length)+" 格的变更明细")
  }catch(e){message(String(e))}
 }
 return <>
  <div className="line v-config">
   <button onClick={edit}><ArrowLeft/>调整版本与主字段</button>
   <SheetPicker catalog={catalog} chosen={sources} change={next=>switchPlan(plans.find(p=>p.sources[0].sheet===next[0].sheet)!)}/>
   {plans.length>1&&<button aria-expanded={overview} onClick={()=>show(!overview)}>{overview?"收起概览":"检查同名工作表"}</button>}
   <span className="clip grow" title={keys.join(" + ")}>按{keys.join(" + ")||"原表行号"}对齐</span>
   <small className="line"><Clock3/>{labels[order]} · 从旧到新</small>
  </div>
  {overview&&<Overview {...{dbId,revision,session,plans}} active={plan} open={switchPlan}/>}
  <div className="v-strip">{sources.map((s,i)=><div key={id(s)} title={s.path+" · "+region(s)}>
    <div className="line"><b>V{i+1}</b><strong className="clip">{s.file}</strong></div>
    <small className="clip">{region(s)}</small>
    <small>创建　{date(s.createdMs)}</small>
    <small>修改　{date(s.modifiedMs)}</small>
   </div>)}</div>
  <div className="line v-ops">
   {stats&&<div className="line v-stats">
    <strong>{num(stats.changedCells)} 格 · 修改 {num(stats.changes)} 次</strong>
    <span>新增 {num(stats.added)}</span><span>删除 {num(stats.removed)}</span>
    {!!stats.ambiguous&&<span className="warn" title="主字段为空或重复，未参与自动配对">待核对 {num(stats.ambiguous)}</span>}
   </div>}
   <div className="grow"/>
   <label><input type="checkbox" checked={only} onChange={e=>{toggle(e.target.checked);move(0)}}/>仅看差异</label>
   <form className="line" onSubmit={e=>{e.preventDefault();search(draft.trim());move(0)}}>
    <input className="txt" placeholder="查找各版本中的值" aria-label="筛选版本行" value={draft} onChange={e=>type(e.target.value)}/>
    {(draft||filter)&&<button className="icon" type="button" title="清除筛选" onClick={()=>{search("");type("");move(0)}}><X/></button>}
    <button className="icon" title="查找各版本中的值"><Search/></button>
   </form>
   {privateData?<small>临时对比 · 不提供复制</small>:<button onClick={copy} disabled={!page?.rows.some(r=>r.cells.some(c=>c.count))} title="按单元格复制本页各版本中的值和修改次数"><Copy/>复制本页变化</button>}
  </div>
  {page?<VersionGrid page={page} sources={sources} keys={keys} orderBy={order}/>:error?
   <div className="center grow"><p className="error">{error}</p><button onClick={()=>retry(n=>n+1)}>重试</button></div>:
   <div className="center grow"><RefreshCw className="spin"/><p>正在按版本对齐记录…</p>
    <button onClick={()=>engine("cancel").catch(e=>message(String(e)))}>取消</button></div>}
  <div className="line v-bottom">
   <small className="clip grow" role="status" title={info}>{info||"统计覆盖全表。颜色越深，修改次数越多。时间来自本机文件属性，无法确定在线编辑时刻。"}</small>
   {page&&<><small>{num(page.total)} 条　{page.total?offset+1:0}–{offset+page.rows.length}</small>
    <button className="icon" title="上一页" onClick={()=>move(Math.max(0,offset-limit))} disabled={!offset}><ChevronLeft/></button>
    <button className="icon" title="下一页" onClick={()=>move(offset+limit)} disabled={offset+limit>=page.total}><ChevronRight/></button></>}
  </div>
 </>
}

export function Versions({dbId,revision,scope,close}:Props){
 const dialog=useRef<HTMLDialogElement>(null)
 const [visible,showHidden]=useState(false)
 const [catalog,load]=useState<Source[]>(),[error,fail]=useState("")
 const [plan,set]=useState<Plan>(),[editing,edit]=useState(true),[attempt,retry]=useState(0)
 const session=useMemo(()=>crypto.getRandomValues(new Uint32Array(4)).join("-"),[dbId,revision,attempt])
 const privateData=catalog?.some(s=>s.memoryOnly)
 const hasSession=privateData||catalog?.some(s=>s.locked)
 const active=useRef("")
 async function unlock(s:Source){
  const entries=await invoke<Source[]>("admin",{op:"version_unlock",args:{session,dbId,revision,id:s.fileId}})
  if(active.current!==session||!entries.length)throw Error("本次临时读取已结束")
  load(items=>items?.flatMap(t=>t.fileId===s.fileId?entries:[t]))
  return entries
 }
 useEffect(()=>{
  const el=dialog.current!
  el.showModal()
  return ()=>el.close()
 },[])
 useEffect(()=>{
  let live=true
  load(undefined);fail("");edit(true)
  active.current=session
  engine<Source[]>("version_catalog",{dbId,revision,session,includeHidden:true}).then(data=>{
   if(!live)return
   const byId=new Map(data.map(s=>[id(s),s]))
   set(p=>{
    if(!p||!p.sources.every(s=>byId.has(id(s))))return
    const sources=ordered(p.sources.map(s=>byId.get(id(s))!),p.order)
    const fields=common(sources)
    return {...p,sources,keys:p.keys.every(k=>fields.includes(k))?p.keys:recommend(sources)}
   })
   load(data)
  }).catch(e=>{if(live)fail(String(e))})
  return ()=>{
   live=false
   active.current=""
   void invoke("admin",{op:"version_clear",args:{session}}).catch(()=>{})
  }
 },[dbId,revision,attempt,session])
 useEffect(()=>{
  if(!hasSession)return
  const stop=listen("private-closed",close)
  return ()=>{void stop.then(f=>f())}
 },[hasSession,close])
 return <dialog onCopyCapture={e=>{if(privateData)e.preventDefault()}} ref={dialog} className="versions" aria-labelledby="version-title" onCancel={e=>{e.preventDefault();close()}}>
  <div className="line v-head"><GitCompareArrows className="accent"/><h2 id="version-title">多版本对比</h2>
   <small className="grow">{editing?"选择同一份表格的不同文件版本":"相邻版本逐次对比 · 最后一份为当前值"}</small>
   <button className="bare" onClick={close}><X/>返回工作台</button>
  </div>
  {!catalog?<div className="center grow">{error?<><p className="error">{error}</p><button onClick={()=>retry(n=>n+1)}>重新加载</button></>:<p>正在读取版本列表…</p>}</div>:
   editing||!plan?<Picker {...{catalog,unlock,visible}} toggleHidden={()=>showHidden(v=>!v)} initialPlan={plan} scope={scope} start={p=>{set(p);edit(false)}}/>:
   <Compare {...{dbId,revision,session,plan}} catalog={catalog.filter(s=>!s.locked&&(visible||!s.hidden))} edit={()=>edit(true)} change={set}/>}
 </dialog>
}
