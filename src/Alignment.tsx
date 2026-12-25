import {useEffect,useLayoutEffect,useMemo,useRef,useState} from "react"
import {useVirtualizer} from "@tanstack/react-virtual"
import {ArrowRight,ChevronLeft,ChevronRight,Copy,RefreshCw,RotateCcw} from "lucide-react"
import {Modal} from "./Chrome"
import {Tick} from "./Control"
import {useMasterColumns,MasterColumnsButton} from "./MasterColumns"
import {AlignmentSession,type Mode,type Report} from "./alignSession"
import {FieldAdvice} from "./FieldAdvice"
import {ColumnSizer,fitWidth,useColumnWidths} from "./ColumnSizer"
import {sheetLabel,isSplitSource,splitOrdinal,rowLabel,copyText,copyTable,distinct,engine,num,visible,type Lookup,type Source,type Patch,type Query,type UI} from "./data"
import "./Alignment.css"
import "./AlignmentEngine.css"

type Pair=Report["items"][number]
type State=Pair["status"]
type Props={source:Source;targets:Source[];lookup:Lookup;query:Query;pref:UI;patch:Patch;revision:number;close:()=>void}
const title={one:"匹配单条",many:"匹配多条",none:"未匹配",blank:"主键空"}
const relation=(p:Pair)=>p.count?(p.sourceCount>1?"多":"一")+"对"+(p.count>1?"多":"一"):title[p.status]
const describe=(s:Source)=>s.file+" / "+sheetLabel(s)
const path=(s:Source)=>s.path+"\n工作表　"+sheetLabel(s)+(isSplitSource(s)?"\n"+splitOrdinal:"")
const ref=(s:Source,column:string)=>({fileId:s.fileId,sheet:s.sheet,block:s.block,column})
const colWidth=154
const rowWidth=58
const modes={plain:"普通",cpu:"多核 CPU",gpu:"WebGPU"}
function describeEngine(stats:Report["stats"]){
 const {backend,threads,reason,gpu,reused,elapsed}=stats
 const actual=backend==="gpu"?"WebGPU":backend==="cpu"&&threads>1?"多核 CPU":"普通 CPU"
 const memory=gpu?.bytes
 return [actual,threads+" 个 CPU 线程",reused?"复用比对结果 · 本页 "+elapsed.toFixed(1)+" ms":"总耗时 "+elapsed.toFixed(1)+" ms",
  reason,backend==="gpu"&&!reused&&gpu?"显卡任务 "+gpu.ms.toFixed(1)+" ms":null,
  memory?"显卡缓冲区 "+(memory>=1048576?(memory/1048576).toFixed(2)+" MiB":memory>=1024?(memory/1024).toFixed(1)+" KiB":memory+" B"):null,
  gpu?.device].filter(Boolean).join("　·　")
}
function Lane({source,fields,items,left,scroll,frozen,copyCell}:{source:Source;copyCell?:(text:string)=>void;fields:string[];items:Pair[];left:boolean;scroll:(n:number)=>void;frozen:string[]}){
 const {headers}=source
 const lane=useRef<HTMLDivElement>(null)
 const [width,size]=useState(0)
 useEffect(()=>{const el=lane.current!;const observer=new ResizeObserver(()=>size(el.clientWidth));observer.observe(el);return ()=>observer.disconnect()},[])
 const [widths,setWidth,resetWidths]=useColumnWidths(left?"alignment-left":"alignment-right",headers)
 const [draft,preview]=useState<{name:string;w:number}>()
 const {sizes,positions,total}=useMemo(()=>{
  const sizes=fields.map(k=>draft?.name===k?draft.w:typeof widths[k]==="number"?widths[k]:colWidth)
  let total=rowWidth
  const positions=sizes.map(w=>{const start=total;total+=w;return start})
  return {sizes,positions,total}
 },[widths,fields,draft])
 // Keep space for scrolling even if a frozen column is widened past the viewport.
 let sticky=0
 while(sticky<frozen.length&&positions[sticky]+sizes[sticky]<=width-102)sticky++
 const virtual=useVirtualizer({horizontal:true,count:fields.length-sticky,getScrollElement:()=>lane.current,estimateSize:i=>sizes[i+sticky],overscan:2})
 useLayoutEffect(()=>virtual.measure(),[virtual,sizes,sticky])
 const visible=virtual.getVirtualItems()
 // Keep the first released handle mounted while the scroll event catches
 // up with a frozen column expanding past the available space.
 const pinned=sticky+(sticky<frozen.length&&visible[0]?.index!==0?1:0)
 const cols=[...Array.from({length:pinned},(_,i)=>i),...visible.map(v=>v.index+sticky)]
 const map=useMemo(()=>new Map(headers.map((name,i)=>[name,i])),[headers])
 const valueAt=(pair:Pair,name:string)=>(left?pair.left:pair.right)[map.get(name)!]??""
 function resize(idx:number,w:number){
  if(lane.current&&idx>=sticky){
   const start=positions[idx]-(positions[sticky]??rowWidth)
   if(start<lane.current.scrollLeft)lane.current.scrollLeft=start
  }
  if(idx<sticky&&positions[idx]+w>width-102&&lane.current)lane.current.scrollLeft=0
  setWidth(fields[idx],w)
 }
 const resetLabel="恢复"+(left?"主表":"目标表")+"默认列宽"
 const line=(pair?:Pair,i=-1)=><div className={"al-row"+(!pair?" al-head":"")} key={i} data-n={i} style={{width:total}}>
  <span className="al-idx" title={isSplitSource(source)?splitOrdinal:undefined}>{!pair?(Object.keys(widths).length?<button className="bare" aria-label={resetLabel} title={resetLabel} onClick={resetWidths}><RotateCcw/>{rowLabel(source)}</button>:rowLabel(source)):left?pair.sourceRow:pair.targetRow??"—"}</span>
  {cols.map(idx=>{
   const name=fields[idx],value=pair?valueAt(pair,name):name
   const copy=pair&&!left&&value.trim()?copyCell:undefined
   return <span onClick={copy?e=>{if(!e.ctrlKey&&!e.metaKey&&!e.shiftKey&&!e.altKey&&e.detail<=1)copy(value)}:undefined}
    className={"clip"+(copy?" copy-value":"")+(!idx?" al-key":"")+(idx<sticky?" al-fix":"")} key={name} title={value}
    style={{width:sizes[idx],left:positions[idx]}}>{value}
    {!pair&&<ColumnSizer name={name} width={sizes[idx]} onChange={w=>resize(idx,w)}
     onPreview={w=>{
      if(w!==undefined&&idx<sticky&&positions[idx]+w>width-102&&lane.current)lane.current.scrollLeft=0
      preview(w===undefined?undefined:{name,w})
     }}
     onFit={()=>resize(idx,fitWidth(name,items.map(p=>valueAt(p,name)),30))}/>}
   </span>
  })}
 </div>
 return <div className="al-lane" ref={lane} onScroll={e=>scroll(e.currentTarget.scrollTop)} tabIndex={0} aria-label={left?"主表明细":"目标表明细"}>
  {line()}{items.map(line)}
 </div>
}

export function Alignment({source,targets,lookup,query,pref,patch,revision,close}:Props){
 const [column,set]=useState(query.linkedCell?.column??lookup.preferredFields.find(k=>source.headers.includes(k))??source.headers[0])
 const [index,pick]=useState(()=>Math.max(0,targets.findIndex(t=>t.headers.includes(column))))
 const target=targets[index]??targets[0]
 const [destination,choose]=useState("")
 const [unique,setUnique]=useState(false)
 const [ambiguous,warn]=useState(false)
 const [offset,go]=useState(0),[status,filter]=useState("all")
 const [error,fail]=useState(""),[message,note]=useState("")
 const [busy,pending]=useState(false),[report,show]=useState<Report>()
 const [session]=useState(()=>new AlignmentSession())
 const [step,progress]=useState("")
 const mode:Mode=pref.alignmentMode==="plain"||pref.alignmentMode==="gpu"?pref.alignmentMode:"cpu"
 const [pageSize,resize]=useState(50)
 const layout=useMasterColumns(source,pref,patch,lookup.preferredFields)
 const container=useRef<HTMLDivElement>(null)
 const requestId=useRef(0)
 const selectedByUser=useRef(false)
 const maxRows=Math.max(1,Math.floor(20000/(source.headers.length+target.headers.length)))
 const limit=Math.min(pageSize,maxRows)
 const left=distinct([column,...layout.columns.map(c=>c.name)])
 const right=distinct([destination,...visible(target,pref.columns)]).filter(name=>name&&(!pref.lookupHideEmpty||!report?.empty.includes(name)))
 const candidates=useMemo(()=>target.headers,[target])
 useEffect(()=>{
  let live=true
  selectedByUser.current=false
  choose("");warn(false);show(undefined);fail("");note("");go(0);filter("all")
  engine<string[]>("linked_targets",{column,names:candidates}).then(names=>{
   if(live&&!selectedByUser.current){
    const mapped=Object.hasOwn(lookup.mappings,column)?lookup.mappings[column].filter(s=>candidates.includes(s)):names
    warn(mapped.length>1)
    choose(mapped.length===1?mapped[0]:"")
   }
  }).catch(e=>{if(live)fail(String(e))})
  return ()=>{live=false}
 },[column,candidates,lookup.mappings])
 useEffect(()=>{
  show(undefined);setUnique(false);note("");fail("");go(0);filter("all");pending(false)
  return ()=>{requestId.current++;session.reset()}
 },[session,mode,column,index,destination,revision,pref.dbId,lookup.filter,lookup.sourceFilters,query.visibleOnly,query.onlineOnly])
 function chooseField(name:string){
  if(busy)return
  selectedByUser.current=true
  choose(name);warn(false)
 }
 async function run(start=0,which=status,hideEmpty=!!pref.lookupHideEmpty,fresh=false,size=limit,uniqueTargets=unique&&which!=="none"&&which!=="blank"){
  if(!destination||busy)return
  const request=++requestId.current
  pending(true);fail("");note("");progress("正在按主表顺序对齐…")
  try{
   const data=await session.read(mode,{dbId:pref.dbId,revision,source:ref(source,column),target:ref(target,destination),
    offset:start,limit:size,status:which,hideEmpty,uniqueTargets,query:lookup.filter,visibleOnly:query.visibleOnly,onlineOnly:query.onlineOnly,
    sourceFilters:lookup.sourceFilters?.map(r=>({column:r.column,values:r.values.map(v=>v.key)}))},fresh,
    label=>{if(request===requestId.current)progress(label)})
   if(request!==requestId.current)return
   show(data);setUnique(uniqueTargets);go(start);filter(which);scroll(0)
  }catch(e){if(request===requestId.current){fail(String(e));show(undefined)}}
  finally{if(request===requestId.current)pending(false)}
 }
 async function copy(){
  if(!report?.items.length)return
  const indexes=(s:Source,fields:string[])=>fields.map(n=>s.headers.indexOf(n))
  const a=indexes(source,left),b=indexes(target,right)
  try{await copyTable(unique?{
    headers:["目标"+rowLabel(target),...right],
    rows:report.items.map(p=>[String(p.targetRow),...b.map(i=>p.right[i]??"")])
   }:{headers:["主表"+rowLabel(source),...left.map(n=>"主表 · "+n),"匹配情况","目标"+rowLabel(target),...right.map(n=>"目标 · "+n)],
    rows:report.items.map(p=>[String(p.sourceRow),...a.map(i=>p.left[i]),relation(p),String(p.targetRow??""),...b.map(i=>p.right[i]??"")])})
   note("已复制本页 "+num(report.items.length)+(unique?" 条独立目标记录":" 行明细"))
  }catch(e){fail(String(e))}
 }
 function scroll(top:number){
  container.current?.querySelectorAll<HTMLElement>(".al-lane,.al-states").forEach(el=>{if(Math.abs(el.scrollTop-top)>.5)el.scrollTop=top})
 }
 const count=report?report.one+report.many+report.none+report.blank:0
 const detail=busy?step:report?describeEngine(report.stats):mode==="gpu"?"仅发送整数匹配键到本机显卡。无法使用显卡时自动切换到 CPU。":
  mode==="cpu"?"按可用处理器并行比对，翻页时复用结果。":"按需逐页比对，使用单个 CPU 线程。"
 return <Modal title="批量比对" close={close} wide>
  <div className="alignment">
   <div className="al-options">
    <div><div className="line"><b>主表</b><span className="clip grow" title={path(source)}>{describe(source)}</span><MasterColumnsButton layout={layout}/></div>
     <label>比对列<select className="grow" aria-label="主表比对列" disabled={busy} value={column} onChange={e=>set(e.target.value)}>{source.headers.map(n=><option key={n}>{n}</option>)}</select></label>
    </div>
    <ArrowRight className="accent"/>
    <div><label><b>目标表</b><select className="grow" aria-label="比对目标表" disabled={busy} value={index} title={path(target)} onChange={e=>pick(+e.target.value)}>
      {targets.map((s,i)=><option key={i} value={i}>{describe(s)}　{formatDir(s.path)}</option>)}</select></label>
     <div className="line al-destination"><label className="grow">对应列<select className="grow" aria-label="目标比对列" value={destination} disabled={busy} onChange={e=>chooseField(e.target.value)}>
      <option value="">{ambiguous?"多个候选，请确认对应列":"选择对应列"}</option>{target.headers.map(n=><option key={n}>{n}</option>)}</select></label>
      {!busy&&<FieldAdvice column={column} names={target.headers} onPick={chooseField}/>}
     </div>
    </div>
   </div>
   <div className="line al-actions">
    <label>计算方式<select aria-label="计算方式" value={mode} disabled={busy} onChange={e=>patch({alignmentMode:e.target.value as Mode})}>
     {Object.entries(modes).map(([key,label])=><option key={key} value={key}>{label}</option>)}
    </select></label>
    <button className="primary" disabled={!destination||busy} onClick={()=>run(0,"all",!!pref.lookupHideEmpty,true)}>{busy&&<RefreshCw className="spin"/>}{busy?"比对中…":"开始比对"}</button>
    <Tick label="忽略全空列" v={!!pref.lookupHideEmpty} change={v=>{if(!busy){patch({lookupHideEmpty:v});if(report)void run(offset,status,v)}}}/>
    <small className="clip grow" title={lookup.filter}>沿用主表{lookup.sourceFilters?.length?" "+lookup.sourceFilters.length+" 列":""}筛选{lookup.filter?"及搜索词「"+lookup.filter+"」":""} · 按编码或名称整格匹配，空值不互配</small>
    <label>每页<select aria-label="比对每页行数" value={limit} disabled={busy} onChange={e=>{
     const size=+e.target.value
     resize(size)
     if(report)void run(0,status,!!pref.lookupHideEmpty,false,size)
    }}>{distinct([10,25,50,100].map(n=>Math.min(n,maxRows))).map(n=><option key={n}>{n}</option>)}</select></label>
    <button disabled={busy||!report?.items.length} onClick={copy}><Copy/>{unique?"复制本页独立目标":"复制本页"}</button>
   </div>
   <small className={"al-engine clip"+(report?.stats.reason?" warn":"")} role="status" title={detail}>{detail}</small>
   {error&&<span role="alert" className="error">{error}</span>}
   {report?<><div className="line al-summary">
    <b>主表 {num(count)} 行</b>
    <button disabled={busy} className={status==="all"?"active":"bare"} onClick={()=>run(0,"all")}>全部</button>
    {(Object.keys(title) as State[]).map(k=><button key={k} className={status===k?"active":"bare"} disabled={busy||!report[k]} onClick={()=>run(0,k)}>{title[k]} {num(report[k])}</button>)}
    <div className="grow"/>{report.stale&&<small className="warn">含未同步的旧数据</small>}
   </div>
   <div className="line al-counts">
    <strong className={report.details>report.distinct?"warn":""}>{num(report.details)} 条匹配明细 · {num(report.distinct)} 条独立目标记录</strong>
    <small className="grow clip" title={"同一笔金额可能多次出现。独立目标按本次筛选的全部页去重，只复制目标表可见列和"+rowLabel(target)+"。"}>{unique?"同一目标行只计一次，左侧显示首条关联":"汇总金额前请切换到独立目标，避免重复计入"}</small>
    <button disabled={busy||!unique} className={!unique?"active":""} onClick={()=>run(0,status,!!pref.lookupHideEmpty,false,limit,false)}>保留明细</button>
    <button disabled={busy||unique||!report.distinct} className={unique?"active":""} onClick={()=>run(0,status,!!pref.lookupHideEmpty,false,limit,true)}>按目标行汇总</button>
   </div>
   {report.items.length?<div className="al-grid" ref={container} aria-busy={busy} onMouseMove={e=>{
     const row=(e.target as HTMLElement).closest<HTMLElement>("[data-n]")
     if(!row)return
     container.current?.querySelectorAll(".al-hover").forEach(el=>el.classList.remove("al-hover"))
     container.current?.querySelectorAll('[data-n="'+row.dataset.n+'"]').forEach(el=>el.classList.add("al-hover"))
    }}>
    <Lane source={source} fields={left} items={report.items} left scroll={scroll} frozen={layout.frozen.length?distinct([column,...layout.frozen]):[]}/>
    <div className="al-states" onWheel={e=>scroll(e.currentTarget.scrollTop+e.deltaY)}>
     <b>匹配情况</b>{report.items.map((p,i)=><span key={i} className={"al-"+p.status} data-n={i} title={"比对值「"+p.key+"」 · "+(p.count?"主表 "+p.sourceCount+" 行 × 目标 "+p.count+" 行 · 当前第 "+p.ordinal+" 条":relation(p))}>{relation(p)}{p.count>0&&<small> {p.sourceCount}×{p.count}</small>}</span>)}
    </div>
    <Lane source={target} fields={right} items={report.items} left={false} scroll={scroll} frozen={[]}
     copyCell={value=>{void copyText(value).then(()=>note("已复制单元格")).catch(e=>fail(String(e)))}}/>
   </div>:<div className="center">主表筛选范围内没有可比对的行</div>}
   <div className="line">
    <small className="grow">{message||"悬停匹配情况查看实际比对值。右侧单击复制值。"}</small>
    <button className="icon" aria-label="比对上一页" disabled={busy||!offset} onClick={()=>run(Math.max(0,offset-limit))}><ChevronLeft/></button>
    {report.total?num(offset+1)+"–"+num(offset+report.items.length):"0"} / {num(report.total)} 行
    <button className="icon" aria-label="比对下一页" disabled={busy||offset+limit>=report.total} onClick={()=>run(offset+limit)}><ChevronRight/></button>
   </div></>:<div className="center"><h2>{busy?"正在按主表顺序对齐…":"选择两列，比对筛选范围内的全部主表行"}</h2>
    <p>每条明细单独展示，找不到的行保留在原位。可单独查看未匹配、多条和空值。</p>
    {(isSplitSource(source)||isSplitSource(target))&&<p>{splitOrdinal}</p>}</div>}
  </div>
 </Modal>
}
function formatDir(path:string){return path.replace(/[^/\\]*$/,"")}
