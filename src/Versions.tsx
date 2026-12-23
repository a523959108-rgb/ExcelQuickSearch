import {useState,useRef,useMemo,useEffect} from "react"
import {ArrowDown,ArrowUp,ArrowLeft,ChevronLeft,ChevronRight,GitCompareArrows,Copy,FileSpreadsheet,Clock3,X,Search,RefreshCw} from "lucide-react"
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
const refs=(sources:Source[])=>sources.map(({fileId,sheet,block})=>({fileId,sheet,block}))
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
 if(!sheets.size)return null
 const match=current&&chosen.every(s=>s.sheet===current)&&sheets.has(current)
 return <label>工作表<select aria-label="切换各版本的同名工作表" value={match?current:""} onChange={e=>change(sheets.get(e.target.value)!)}>
  {!match&&<option disabled value="">分别指定</option>}
  {[...sheets.keys()].map(n=><option key={n}>{n}</option>)}
 </select></label>
}
function Picker({catalog,initialPlan,scope,start}:{catalog:Source[];initialPlan?:Plan;scope?:SheetRef[];start:(plan:Plan)=>void}){
 const [chosen,select]=useState(()=>initialPlan?.sources??initial(catalog,scope))
 const [keys,setKeys]=useState(()=>initialPlan?.keys??recommend(chosen))
 const [order,sort]=useState<Order>(initialPlan?.order??"created")
 const [needle,filter]=useState("")
 const [sheet,setSheet]=useState("")
 const allSheets=useMemo(()=>distinct(catalog.map(s=>s.sheet)),[catalog])
 const selected=useMemo(()=>new Set(chosen.map(id)),[chosen])
 const candidates=useMemo(()=>catalog.filter(s=>(!sheet||s.sheet===sheet)&&
  (s.path+" "+s.sheet+" "+s.block).toLowerCase().includes(needle.trim().toLowerCase())),[catalog,sheet,needle])
 const fields=useMemo(()=>common(chosen),[chosen])
 const list=useRef<HTMLDivElement>(null)
 const virtual=useVirtualizer({count:candidates.length,getScrollElement:()=>list.current,estimateSize:()=>58,overscan:8})
 useEffect(()=>{if(list.current)list.current.scrollTop=0},[sheet,needle])
 function choose(next:Source[],reset=false){
  select(ordered(next,order))
  if(reset||!chosen.length||keys.some(k=>!common(next).includes(k)))setKeys(recommend(next))
 }
 function move(i:number,dir:number){
  const next=[...chosen]
  next.splice(i+dir,0,...next.splice(i,1));sort("manual");select(next)
 }
 const rows=chosen.reduce((a,s)=>a+(s.rows??0),0)
 return <>
  <div className="v-setup">
   <div className="v-source">
    <div className="line v-section"><strong className="grow">选择版本</strong><small>每份文件选一张表或一个表块</small></div>
    <div className="line v-tools"><input className="txt grow" placeholder="查找文件、目录或工作表" aria-label="筛选可选版本" value={needle} onChange={e=>filter(e.target.value)}/>
     <select aria-label="按工作表筛选" value={sheet} onChange={e=>setSheet(e.target.value)}><option value="">全部工作表</option>
      {allSheets.map(n=><option key={n}>{n}</option>)}</select>
    </div>
    <div ref={list} className="v-list">
     {!candidates.length&&<p className="center">没有匹配的工作表</p>}
     <div style={{height:virtual.getTotalSize(),position:"relative"}}>
      {virtual.getVirtualItems().map(v=>{
       const s=candidates[v.index],checked=selected.has(id(s))
       return <label key={id(s)} title={s.path} style={{top:v.start}} className={checked?"v-checked":""}>
        <input type="checkbox" aria-label={s.file+" / "+s.sheet+" / "+s.block} checked={checked}
         disabled={!checked&&chosen.length>=20&&!chosen.some(t=>t.fileId===s.fileId)}
         onChange={()=>choose(checked?chosen.filter(t=>id(t)!==id(s)):chosen.some(t=>t.fileId===s.fileId)?
          chosen.map(t=>t.fileId===s.fileId?s:t):[...chosen,s])}/>
        <FileSpreadsheet/><div className="grow"><strong className="clip">{s.file}</strong>
         <small className="clip">{s.sheet}　·　{s.block}　·　{num(s.rows??0)} 行</small></div>
       </label>
      })}
     </div>
    </div>
   </div>
   <div className="v-plan">
    <div className="line v-section">
     <strong>对比顺序 · {chosen.length} 份</strong>
     <button className="bare" disabled={!chosen.length} onClick={()=>choose([])}>清空</button>
     <div className="grow"/>
     <SheetPicker {...{catalog,chosen}} change={v=>choose(v,true)}/>
     <select aria-label="版本排序" value={order} onChange={e=>{const o=e.target.value as Order;sort(o);select(ordered(chosen,o))}}>
      {(["created","modified","manual"] as Order[]).map(o=><option value={o} key={o}>{labels[o]}</option>)}</select>
    </div>
    <div className="v-order grow">
     {!chosen.length&&<p className="center">从左侧选择 2 至 20 份文件，从旧到新逐次比较</p>}
     {chosen.map((s,i)=><div className="line" key={id(s)}>
      <b>V{i+1}</b><div className="grow">
       <div className="clip" title={s.path}>{s.file}　·　{s.sheet}　·　{s.block}</div>
       <small className="clip">创建　{date(s.createdMs)}　　修改　{date(s.modifiedMs)}</small>
      </div>
      <button className="icon" title="上移" disabled={!i} onClick={()=>move(i,-1)}><ArrowUp/></button>
      <button className="icon" title="下移" disabled={i===chosen.length-1} onClick={()=>move(i,1)}><ArrowDown/></button>
      <button className="icon" title="移除此版本" onClick={()=>choose(chosen.filter(t=>id(t)!==id(s)))}><X/></button>
     </div>)}
    </div>
    <p className="v-tip">在线文档下载后可按本地创建时间排序，读不到时使用修改时间。复制或解压可能改变时间，请核对顺序，必要时用箭头调整。</p>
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
   <small className="grow clip">可自动预选同目录下名称相近的版本。仅比较已索引的数据，源文件保持只读。</small>
   <span className={rows>500000?"error":""}>{num(rows)} 行{rows>500000?" · 超过 50 万行上限":""}</span>
   <button className="primary" disabled={chosen.length<2||rows>500000} onClick={()=>start({sources:chosen,keys,order})}><GitCompareArrows/>开始对比</button>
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
function Overview({dbId,revision,plans,active,open}:Pick<Props,"dbId"|"revision">&{
 plans:Plan[];active:Plan;open:(p:Plan)=>void
}){
 const [results,set]=useState<Summary[]>([])
 useEffect(()=>{
  let live=true
  async function run(){
   for(const p of plans){
    if(!live)return
    try{
     const page=await engine<VersionPage>("versions",{dbId,revision,keys:p.keys,sources:refs(p.sources),limit:1,offset:0})
     if(live)set(a=>[...a,{page:{...page,rows:[]}}])
    }catch(e){if(live)set(a=>[...a,{error:String(e)}])}
   }
  }
  void run()
  return ()=>{live=false}
 },[dbId,revision,plans])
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

function Compare({dbId,revision,catalog,plan,edit,change}:Pick<Props,"dbId"|"revision">&{
 catalog:Source[];plan:Plan;edit:()=>void;change:(p:Plan)=>void
}){
 const {keys,sources,order}=plan
 const [offset,move]=useState(0),[only,toggle]=useState(false)
 const [draft,type]=useState(""),[filter,search]=useState("")
 const [attempt,retry]=useState(0),[info,message]=useState("")
 const width=new Set(sources.flatMap(s=>s.headers)).size
 const limit=Math.max(1,Math.min(100,Math.floor(20000/Math.max(width,1)),Math.floor(1000000/(Math.max(width,1)*sources.length))))
 const request=useMemo(()=>({dbId,revision,sources:refs(sources),
  keys,offset,limit,filter,changesOnly:only}),[dbId,revision,plan,offset,limit,filter,only,attempt])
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
  if(!page)return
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
  {overview&&<Overview {...{dbId,revision,plans}} active={plan} open={switchPlan}/>}
  <div className="v-strip">{sources.map((s,i)=><div key={id(s)} title={s.path+" · "+s.sheet+" · "+s.block}>
    <div className="line"><b>V{i+1}</b><strong className="clip">{s.file}</strong></div>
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
   <button onClick={copy} disabled={!page?.rows.some(r=>r.cells.some(c=>c.count))} title="按单元格复制本页各版本中的值和修改次数"><Copy/>复制本页变化</button>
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
 const [catalog,load]=useState<Source[]>(),[error,fail]=useState("")
 const [plan,set]=useState<Plan>(),[editing,edit]=useState(true),[attempt,retry]=useState(0)
 useEffect(()=>{
  const el=dialog.current!
  el.showModal()
  return ()=>el.close()
 },[])
 useEffect(()=>{
  let live=true
  load(undefined);fail("");edit(true)
  engine<Source[]>("version_catalog",{dbId,revision}).then(data=>{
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
  return ()=>{live=false}
 },[dbId,revision,attempt])
 return <dialog ref={dialog} className="versions" aria-labelledby="version-title" onCancel={e=>{e.preventDefault();close()}}>
  <div className="line v-head"><GitCompareArrows className="accent"/><h2 id="version-title">多版本对比</h2>
   <small className="grow">{editing?"选择同一份表格的不同文件版本":"相邻版本逐次对比 · 最后一份为当前值"}</small>
   <button className="bare" onClick={close}><X/>返回工作台</button>
  </div>
  {!catalog?<div className="center grow">{error?<><p className="error">{error}</p><button onClick={()=>retry(n=>n+1)}>重新加载</button></>:<p>正在读取版本列表…</p>}</div>:
   editing||!plan?<Picker catalog={catalog} initialPlan={plan} scope={scope} start={p=>{set(p);edit(false)}}/>:
   <Compare {...{dbId,revision,catalog,plan}} edit={()=>edit(true)} change={set}/>}
 </dialog>
}
