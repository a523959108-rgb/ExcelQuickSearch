import {invoke} from "@tauri-apps/api/core"
import {listen} from "@tauri-apps/api/event"
import {useState,useRef,useMemo,useEffect} from "react"
import {ArrowDown,ArrowUp,ArrowLeft,ChevronLeft,ChevronRight,GitCompareArrows,Copy,FileSpreadsheet,Clock3,X,Search,RefreshCw,ChevronDown,LockKeyhole} from "lucide-react"
import {useVirtualizer} from "@tanstack/react-virtual"
import {isSplitSource,engine,num,distinct,copyTable,type SheetRef} from "./data"
import {VersionGrid,VersionTimelineButton,type VersionSource as Source,type VersionPage,type Coverage} from "./VersionGrid"
import {changeCount,copyChanges,rankedChanges,valueView,versionDirectories,versionViews,type VersionView} from "./versionFilters"
import type {VersionDiffExport} from "../contracts/ipc"
import "./Versions.css"

type Order="created"|"modified"|"manual"
type Mapping=Record<string,Record<string,string>>
type Plan={sources:Source[];order:Order;keys:string[];mapping?:Mapping}
type Sync={sync:()=>Promise<void>;syncing:boolean}
type Props=Sync&{dbId:string;revision?:number;close:()=>void;scope?:SheetRef[]}
const labels={created:"本地创建时间",modified:"最后修改时间",manual:"手动顺序"}
const clock=new Intl.DateTimeFormat("zh-CN",{year:"numeric",month:"2-digit",day:"2-digit",hour:"2-digit",minute:"2-digit",second:"2-digit",hourCycle:"h23"})
const date=(ms:number|null)=>ms&&ms>0?clock.format(ms):"无法读取"
const id=({fileId,sheet,block}:Source)=>JSON.stringify([fileId,sheet,block])
const mapped=(s:Source,k:string,mapping?:Mapping)=>{
 const fields=mapping?.[id(s)]
 if(fields&&Object.hasOwn(fields,k))return fields[k]
 if(s.headers.includes(k))return k
 const clean=(v:string)=>v.normalize("NFKC").toLowerCase().replace(/[\s_-]/g,"").replace(/^crm/,"")
 const matches=s.headers.filter(h=>clean(h)===clean(k))
 return matches.length===1?matches[0]:""
}
function refs({sources,keys,mapping}:Plan){
 return sources.map(s=>({fileId:s.fileId,sheet:s.sheet,block:s.block,memoryOnly:s.memoryOnly,mappedKeys:keys.map(k=>mapped(s,k,mapping))}))
}
function valid(plan:Plan){
 return plan.sources.every(s=>{
  const actual=plan.keys.map(k=>mapped(s,k,plan.mapping))
  return new Set(actual).size===actual.length&&actual.every(h=>s.headers.includes(h))&&
   plan.keys.every(k=>!s.headers.includes(k)||actual.includes(k))
 })
}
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
function CoveragePreview({coverage,trial}:{coverage:Coverage[];trial?:boolean}){
 return <div className="v-preview" role="status">
  {trial&&<strong>试用后待核对 {num(coverage.reduce((n,c)=>n+c.pending,0))} 条</strong>}
  {coverage.map((c,i)=><span className={c.pending?"warn":""} key={i}>V{i+1} · {num(c.total)} 行　重复 {num(c.duplicate)} 行（{c.total?(c.duplicate/c.total*100).toFixed(1):0}%）　空键 {num(c.missing)}　待核对 {num(c.pending)}</span>)}
 </div>
}
function Picker({catalog,initialPlan,scope,start,unlock,visible,toggleHidden,access,remember,sync,syncing}:Sync&{
 access:Access;remember:(p:Plan)=>void
 catalog:Source[];initialPlan?:Plan;scope?:SheetRef[];start:(plan:Plan)=>void
 unlock:(s:Source)=>Promise<Source[]>;visible:boolean;toggleHidden:()=>void
}){
 const [chosen,select]=useState(()=>initialPlan?.sources??initial(catalog,scope))
 const [keys,setKeys]=useState(()=>initialPlan?.keys??recommend(chosen))
 const [mapping,map]=useState<Mapping>(initialPlan?.mapping??{})
 const [custom,customize]=useState(()=>!!initialPlan?.keys.some(k=>initialPlan.sources.some(s=>mapped(s,k,initialPlan.mapping)!==k)))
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
 const allFields=useMemo(()=>distinct(chosen.flatMap(s=>s.headers)),[chosen])
 const plan=useMemo(()=>({sources:chosen,keys,order,mapping}),[chosen,keys,order,mapping])
 const [preview,showPreview]=useState<{plan:Plan;coverage?:Coverage[];error?:string}>()
 const current=preview?.plan===plan?preview:undefined
 const needsMapping=keys.some(k=>!fields.includes(k)||chosen.some(s=>mapped(s,k,mapping)!==k))
 const ok=valid(plan)
 useEffect(()=>remember(plan),[plan])
 async function checkKeys(){
  showPreview({plan})
  try{
   const {coverage}=await engine<Pick<VersionPage,"coverage">>("versions",{...access,includeHidden:chosen.some(s=>s.hidden),keys,sources:refs(plan),previewKeys:true})
   showPreview({plan,coverage})
  }catch(e){showPreview({plan,error:String(e)})}
 }
 const list=useRef<HTMLDivElement>(null)
 const virtual=useVirtualizer({count:candidates.length,getScrollElement:()=>list.current,estimateSize:()=>80,overscan:8})
 useEffect(()=>{if(list.current)list.current.scrollTop=0},[needle])
 function choose(next:Source[],reset=false){
  select(ordered(next,order))
  if(reset||!chosen.length||!next.length||keys.some(k=>!next.some(s=>s.headers.includes(k)))) {
   setKeys(recommend(next));map({});customize(false)
  }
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
 const ready=chosen.length>=2&&rows<=500000&&!needsSelection&&pending===undefined&&ok&&!syncing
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
      <button className={"bare"+(custom?" active":"")} aria-pressed={custom} onClick={()=>customize(!custom)}>逐版本指定对应列</button>
      <button className="bare" onClick={()=>{setKeys(recommend(chosen));map({});customize(false)}}>推荐字段</button>
      <button className={"bare"+(!keys.length?" active":"")} onClick={()=>setKeys([])}>按行号</button></div>
     <div className="wrap">{(custom||needsMapping?allFields:fields).map(name=><label key={name}>
      <input type="checkbox" checked={keys.includes(name)} onChange={e=>setKeys(e.target.checked?[...keys,name]:keys.filter(k=>k!==name))}/>{name}</label>)}</div>
     {(custom||needsMapping)&&!!keys.length&&<div className="v-matrix">
      <p>每个主字段只勾选一次，再为各版本选择对应列。请确认自动建议的近似列名。</p>
      {chosen.map((s,i)=><div className="line" key={id(s)}>
       <strong title={s.path}>V{i+1}</strong><span className="clip" title={s.path}>{s.file}</span>
       {keys.map(k=><label key={k}>{k} →
        <select aria-label={"V"+(i+1)+" "+k+" 对应列"} value={mapped(s,k,mapping)} onChange={e=>map({...mapping,[id(s)]:{...mapping[id(s)],[k]:e.target.value}})}>
         <option value="">请选择列</option>{s.headers.map(h=><option key={h}>{h}</option>)}
        </select>
       </label>)}
      </div>)}
     </div>}
     {!ok?<p className="warn">对应列缺失或重复，请逐版检查。对应列不可覆盖已有同名列。</p>:keys.length?<p>主字段为空或重复时，原记录会单独列为待核对。</p>:<p className="warn">当前按原表行号对齐。插行或调序可能造成误判。列名不同可点「逐版本指定对应列」。</p>}
     {current?.coverage&&<CoveragePreview coverage={current.coverage}/>}
     {current?.error&&<p className="error" role="alert">{current.error}</p>}
    </div>
   </div>
  </div>
  <div className="line v-bottom">
   <small className="grow clip">{chosen.some(s=>s.memoryOnly)?"临时对比不入库、不提供复制，关闭后清除。":"同目录中名称相近的版本会自动预选。每份文件只读，原表保持不变。"}</small>
   <span className={rows>500000?"error":""}>{num(rows)} 行{rows>500000?" · 超过 50 万行上限":""}</span>
   {current?.error?.includes("来源有变化")&&<button disabled={syncing} onClick={()=>sync().catch(e=>fail(String(e)))}>同步来源</button>}
   {!!keys.length&&<button disabled={!ready||!!(current&&!current.coverage&&!current.error)} onClick={checkKeys}>{current&&!current.coverage&&!current.error?"正在核对…":"预览重复率"}</button>}
   <button className="primary" disabled={!ready} onClick={()=>start(plan)}><GitCompareArrows/>开始对比</button>
  </div>
 </>
}

type Summary={page?:VersionPage;error?:string}
function summaryText(page:VersionPage){
 const {changes,added,removed,ambiguous}=page.stats
 const schema=page.structure.length>0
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
     const page=await engine<VersionPage>("versions",{dbId,revision,session,includeHidden:p.sources.some(s=>s.hidden),keys:p.keys,sources:refs(p),limit:1,offset:0})
     if(live)set(a=>[...a,{page:{...page,rows:[],headers:[],fieldChanges:[],coverage:[]}}])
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
      <strong>{sheet}</strong> {summaryText(page)}
      <small className="clip">按{p.keys.join(" + ")||"原表行号"}</small>
     </VersionTimelineButton>:<button className="bare" title={error} onClick={()=>open(p)}>{sheet} · {error?"检查失败":"等待检查"}</button>}
   </div>
  })}
 </div>
}

function Compare({dbId,revision,session,catalog,plan,edit,change,sync,syncing}:Access&Sync&{
 catalog:Source[];plan:Plan;edit:()=>void;change:(p:Plan)=>void
}){
 const {keys,sources,order}=plan
 const [offset,move]=useState(0),[view,setView]=useState<VersionView>("all")
 const [field,setField]=useState<string>()
 const [draft,type]=useState(""),[filter,search]=useState("")
 const [attempt,retry]=useState(0),[info,message]=useState("")
 const directories=useMemo(()=>versionDirectories(sources),[sources])
 const width=useMemo(()=>new Set(sources.flatMap(s=>s.headers)).size,[sources])
 const limit=Math.max(1,Math.min(100,Math.floor(20000/Math.max(width,1)),Math.floor(1000000/(Math.max(width,1)*sources.length))))
 const privateData=sources.some(s=>s.memoryOnly)
 const request=useMemo(()=>({dbId,revision,session,includeHidden:sources.some(s=>s.hidden),sources:refs(plan),
  keys,offset,limit,filter,changesOnly:view==="differences",changeField:field,
  changeKind:view==="differences"?"all" as const:view}),[dbId,revision,session,plan,offset,limit,filter,view,field,attempt])
 const [response,set]=useState<{request:typeof request;page?:VersionPage;error?:string}>()
 const {page,error}=response?.request===request?response:{}
 const changes=useMemo(()=>rankedChanges(page?.fieldChanges??[],view),[page?.fieldChanges,view])
 const affected=useMemo(()=>changes.filter(c=>changeCount(c,view)>0).length,[changes,view])
 const activeFilter=!!filter||view!=="all"||!!field
 const pendingSearch=draft.trim()!==filter
 function chooseView(next:VersionView){
  if(!valueView(next))setField(undefined)
  setView(next);move(0)
 }
 function chooseField(name?:string){
  if(name&&!valueView(view))setView("modified")
  setField(name);move(0)
 }
 // Keep the chosen key(s) when switching between compatible sheets. A new
 // schema gets a separate recommendation, shown alongside its summary.
 const perSheet=useRef(new Map<string,Plan>())
 const plans=useMemo(()=>[...sameSheets(catalog,sources).values()].map(list=>{
  if(list.every((s,i)=>id(s)===id(sources[i])))return plan
  const previous=perSheet.current.get(id(list[0]))
  if(previous)return previous
  const fields=common(list)
  return {sources:list,order,keys:keys.every(k=>fields.includes(k))?keys:recommend(list)}
 }),[plan])
 const [overview,show]=useState(false)
 function switchPlan(next:Plan){
  if(sources.every(s=>s.sheet===sources[0].sheet))perSheet.current.set(id(sources[0]),plan)
  chooseView(view==="differences"?"differences":"all");search("");type("");change(next)
 }
 useEffect(()=>{
  let live=true
  message("")
  engine<VersionPage>("versions",request).then(page=>{
   if(live)set({request,page})
  }).catch(e=>{if(live)set({request,error:String(e)})})
  return ()=>{live=false}
 },[request])
 const stats=page?.stats
 const [saving,save]=useState<"all"|"filtered">()
 const [trial,propose]=useState<{plan:Plan;coverage?:Coverage[];error?:string}>()
 useEffect(()=>propose(undefined),[request])
 const duplicates=page?.coverage.some(c=>c.duplicate)
 const blanks=page?.coverage.some(c=>c.missing)
 const suggestion=duplicates&&common(sources).find(k=>/^(期次|分期序号|行项目号|明细编号|行号|序号)$/.test(k)&&!keys.includes(k))
 const added=page?.structure.filter(v=>v.added)??[],removed=page?.structure.filter(v=>!v.added)??[]
 async function tryKey(field:string){
  const next={...plan,keys:[...keys,field]}
  propose({plan:next})
  try{
   const {coverage}=await engine<Pick<VersionPage,"coverage">>("versions",{...request,sources:refs(next),keys:next.keys,previewKeys:true})
   propose(t=>t?.plan===next?{plan:next,coverage}:t)
  }catch(e){propose(t=>t?.plan===next?{plan:next,error:String(e)}:t)}
 }
 async function exportDiff(exportScope:"all"|"filtered"){
  const filtered=exportScope==="filtered"
  if(!page||privateData||saving||syncing||(filtered&&(pendingSearch||!page.matchedDetails)))return
  save(exportScope);message(filtered?"正在导出所有页的筛选差异…":"正在导出当前工作表全部版本差异…")
  try{
   const output:VersionDiffExport={format:"xlsx",fileName:filtered?"版本差异-筛选.xlsx":"版本差异.xlsx",
    versionDiff:{...request,revision:page.revision,exportScope}}
   const result=await invoke<{path:string;count:number}|null>("export_book",{request:output})
   message(result?"已导出"+(filtered?"筛选":"全部")+"差异 "+num(result.count)+" 条至 "+result.path:"已取消导出")
  }catch(e){message(String(e))}
  finally{save(undefined)}
 }
 async function copy(){
  if(!page||privateData||pendingSearch)return
  const rows=copyChanges(page)
  if(!rows.length)return
  try{
   await copyTable({headers:[keys.join(" + ")||"行号","字段","修改次数",...sources.map((s,i)=>"V"+(i+1)+" "+(directories[i]?directories[i]+"/":"")+s.file)],rows})
   message("已复制 "+num(rows.length)+" 格的变更明细")
  }catch(e){message(String(e))}
 }
 const hint=pendingSearch?"按 Enter 应用输入的查找条件，或清除输入。":
  view==="net"?"各版都有这行和这列，且末版值不同于首版。空单元格也参与对比。":
  view==="restored"?"曾还原指从首版起连续可比，改动后回到首版值。还原后再次修改也计入。":
  view==="rows"?"悬停行状态查看增删发生在哪两版之间，包括中途删除后恢复的记录。":
  view==="pending"?"待核对记录的主字段为空或在某版重复，无法确认增删和修改。":
  view==="modified"?"蓝色标出命中格。"+(privateData?"临时对比不提供复制或导出。":"复制只取本页，筛选导出包含所有页的逐次修改。"):
  "颜色越深，修改次数越多。时间来自本机文件属性，无法确定在线编辑时刻。"
 return <>
  <div className="line v-config">
   <button onClick={edit}><ArrowLeft/>调整版本与主字段</button>
   <SheetPicker catalog={catalog} chosen={sources} change={next=>switchPlan(plans.find(p=>p.sources[0].sheet===next[0].sheet)!)}/>
   {plans.length>1&&<button aria-expanded={overview} onClick={()=>show(!overview)}>{overview?"收起概览":"检查同名工作表"}</button>}
   <span className="clip grow" title={keys.join(" + ")}>按{keys.join(" + ")||"原表行号"}对齐</span>
   <small className="line"><Clock3/>{labels[order]} · 从旧到新</small>
  </div>
  {overview&&<Overview key={JSON.stringify(refs(plan))} {...{dbId,revision,session,plans}} active={plan} open={switchPlan}/>}
  <div className="v-strip">{sources.map((s,i)=><div key={id(s)} title={s.path+" · "+region(s)}>
    <div className="line"><b>V{i+1}</b><strong className="clip">{directories[i]&&directories[i]+"/"}{s.file}</strong></div>
    <small className="clip">{region(s)}</small>
    <small>创建　{date(s.createdMs)}</small>
    <small>修改　{date(s.modifiedMs)}</small>
   </div>)}</div>
  {!!stats?.ambiguous&&<div className="v-warning">
   <div className="line">
    <strong className="warn">{num(stats.ambiguous)} 条待核对，{keys.join("＋")} {duplicates?"重复":""}{duplicates&&blanks?"或":""}{blanks?"为空":""}</strong>
    <span className="grow">这些行未计入修改和增删</span>
    {suggestion&&!trial&&<button onClick={()=>tryKey(suggestion)}>试用 {[...keys,suggestion].join("＋")}</button>}
    {trial&&<>
     <button className="primary" disabled={!trial.coverage} onClick={()=>{propose(undefined);switchPlan(trial.plan)}}>采用 {trial.plan.keys.join("＋")}</button>
     <button onClick={()=>propose(undefined)}>取消试用</button>
    </>}
    {!trial&&<button onClick={edit}>调整主字段</button>}
   </div>
   {trial&&(trial.coverage?<CoveragePreview trial coverage={trial.coverage}/>:<small>{trial.error||"正在预览候选主字段，原对比尚未更改…"}</small>)}
  </div>}
  {stats&&<div className="line v-stats">
    <small>{stats.ambiguous?"可核对部分":"全表"}</small>
    <strong>{num(stats.changedCells)} 格 · 修改 {num(stats.changes)} 次</strong>
    <span>新增 {num(stats.added)}</span><span>删除 {num(stats.removed)}</span>
    {!!added.length&&<span title={added.map(v=>"V"+(v.version+1)+" "+v.field).join("\n")}>新增字段 {num(added.length)}</span>}
    {!!removed.length&&<span title={removed.map(v=>"V"+(v.version+1)+" "+v.field).join("\n")}>删除字段 {num(removed.length)}</span>}
    {activeFilter&&<span className="v-match">命中 {num(page.total)} 条记录 · {num(page.matchedDetails??0)} 条明细</span>}
  </div>}
  <div className="line v-ops">
   <select aria-label="筛选差异类型" value={view} onChange={e=>chooseView(e.target.value as VersionView)} title={hint}>
    {Object.entries(versionViews).map(([key,label])=><option key={key} value={key}>{label}</option>)}
   </select>
   <select aria-label="筛选修改字段" className="v-field" value={field??""}
    disabled={!field&&!changes.length} title={field?"仅看「"+field+"」字段的修改":"按全表命中格数排列。选择字段只看该列的改动。"}
    onChange={e=>chooseField(e.target.value||undefined)}>
    <option value="">{view==="rows"||view==="pending"?"不限定字段":"全部字段"+(changes.length?" · "+num(affected)+" 列"+(view==="net"||view==="restored"?"命中":"有修改"):"")}</option>
    {field&&!page&&<option value={field}>{field}</option>}
    {page&&changes.map(c=>{
     const name=page.headers[c.column]
     return <option key={c.column} value={name}>{name} · {num(changeCount(c,view))} 格{view==="net"||view==="restored"?"":" / "+num(c.changes)+" 次"}</option>
    })}
   </select>
   <form className="line" onSubmit={e=>{e.preventDefault();search(draft.trim());move(0)}}>
    <input className="txt grow" placeholder="查找各版本中的值" aria-label="筛选版本行" value={draft} onChange={e=>type(e.target.value)}/>
    {(draft||filter)&&<button className="icon" type="button" title="清除筛选" onClick={()=>{search("");type("");move(0)}}><X/></button>}
    <button className="icon" title="查找各版本中的值"><Search/></button>
   </form>
   {activeFilter&&<button className="bare" onClick={()=>{chooseView("all");search("");type("")}}>清除条件</button>}
   <div className="grow"/>
   {privateData?<small>临时对比 · 不提供复制或导出</small>:<>
    <button onClick={copy} disabled={pendingSearch||!page?.rows.some(r=>r.cells.some(c=>c.count&&!c.excluded))} title="按单元格复制本页命中字段的各版本值和修改次数"><Copy/>复制本页变化</button>
    {activeFilter&&<button disabled={!page?.matchedDetails||!!saving||syncing||pendingSearch} onClick={()=>exportDiff("filtered")} title="导出所有页命中的逐次明细，不含整表结构变化。"><FileSpreadsheet/>{saving==="filtered"?"导出中…":"导出筛选差异"}</button>}
    <button className={activeFilter?"bare":""} disabled={!page||!!saving||syncing} onClick={()=>exportDiff("all")} title="当前工作表全部版本，不受筛选或分页限制。包含字段修改、整行增删、结构变化和待核对记录。">{!activeFilter&&<FileSpreadsheet/>}{saving==="all"?"导出中…":"导出全部差异"}</button>
   </>}
  </div>
  {page?<VersionGrid page={page} sources={sources} keys={keys} orderBy={order} view={view} field={field} chooseField={chooseField}/>:error?
   <div className="center grow"><p className="error">{error}</p>
    {error.includes("来源有变化")&&<button className="primary" disabled={syncing} onClick={()=>sync().catch(e=>message(String(e)))}>{syncing?"同步中…":"同步后重新对比"}</button>}
    <button onClick={()=>retry(n=>n+1)}>重试</button></div>:
   <div className="center grow"><RefreshCw className="spin"/><p>正在按版本对齐记录…</p>
    <button onClick={()=>engine("cancel").catch(e=>message(String(e)))}>取消</button></div>}
  <div className="line v-bottom">
   <small className="clip grow" role="status" title={info||hint}>{info||hint}</small>
   {page&&<><small>{num(page.total)} 条　{page.total?offset+1:0}–{offset+page.rows.length}</small>
    <button className="icon" title="上一页" onClick={()=>move(Math.max(0,offset-limit))} disabled={!offset}><ChevronLeft/></button>
    <button className="icon" title="下一页" onClick={()=>move(offset+limit)} disabled={offset+limit>=page.total}><ChevronRight/></button></>}
  </div>
 </>
}

export function Versions({dbId,revision,scope,close,sync,syncing}:Props){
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
  load(undefined);fail("")
  active.current=session
  engine<Source[]>("version_catalog",{dbId,revision,session,includeHidden:true}).then(entries=>{
   if(!live)return
   const data=entries.filter(s=>!isSplitSource(s))
   const byId=new Map(data.map(s=>[id(s),s]))
   if(plan){
    const sources=ordered(plan.sources.flatMap(s=>byId.get(id(s))??[]),plan.order)
    const next={...plan,sources}
    if(sources.length!==plan.sources.length||!valid(next)){
     edit(true);fail("部分版本或主字段已变化，请重新确认对应关系。")
    }
    set(next)
   }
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
  {!!catalog&&error&&<p className="error" role="alert">{error}</p>}
  {!catalog?<div className="center grow">{error?<><p className="error">{error}</p><button onClick={()=>retry(n=>n+1)}>重新加载</button></>:<p>正在读取版本列表…</p>}</div>:
   editing||!plan?<Picker {...{catalog,unlock,visible,sync,syncing}} access={{dbId,revision,session}} remember={set} toggleHidden={()=>showHidden(v=>!v)} initialPlan={plan} scope={scope} start={p=>{fail("");set(p);edit(false)}}/>:
   <Compare {...{dbId,revision,session,plan,sync,syncing}} catalog={catalog.filter(s=>!s.locked&&(visible||!s.hidden))} edit={()=>edit(true)} change={set}/>}
 </dialog>
}
