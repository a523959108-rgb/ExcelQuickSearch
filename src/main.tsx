import {Versions, SheetEditor, ExportDialog} from "./DeferredDialogs"
import {ActiveFilters} from "./ColumnFilter"
import {useState,useRef,useEffect,useMemo} from "react"
import {createRoot} from "react-dom/client"
import {create} from "zustand"
import {invoke} from "@tauri-apps/api/core"
import {Undo2,SquareSplitHorizontal,MousePointerClick,GitCompareArrows,PanelLeftOpen,KeyRound,Search,Settings2,X,Plus,History as Clock,SlidersHorizontal,Copy,Pin,Download,CircleHelp,RefreshCw,FolderPlus,ListChecks,Files,ChevronLeft,ChevronRight,Database,Table2,LockKeyhole,TriangleAlert,FileSearch,BookOpenText,Ellipsis,SunMoon,Activity} from "lucide-react"
import {Brand,Modal,SyntaxHelp} from "./Chrome"
import {QuickBar,QuickEditor} from "./QuickConditions"
import {LookupHeading,LookupPane,LookupTools,lookupView} from "./LinkedLookup"
import {SheetTree} from "./SheetTree"
import {rereadFile} from "./rereadFile"
import {PrimaryDialog,scopedCatalog} from "./PrimaryDialog"
import {Results,type Board} from "./Results"
import {BatchPanel,type BatchDrafts} from "./BatchPanel"
import {BatchResults,type ReviewSubset} from "./BatchResults"
import {Text,Tick,Pick,SearchOptions,AliasDialog,History,CustomCopy,KeyDialog,scopes} from "./Control"
import {Detail,Snapshots,CheckList,areaLabel,type OpenSource} from "./Snapshots"
import {remapSnapshotChoice} from "./snapshotFields"
import {pruneSnapshotChoice,selectionCounts} from "./selectionState"
import {Settings} from "./Settings"
import {single} from "./searchInput"
import {useDesk,useEvent} from "./useDesk"
import {isSplitSource,address,engine,clearChoice,distinct,snapshotDelivery,snapshotSources,findPinnedSnapshot,summary,project,copyTable,num,basename,limit,getValue,type UI,type Kind,type Choice,type Hit,type ExportSource,type Area,type TableData,type Compare,type Totals,type Mode,type Query,type Lookup,type Scope,type Page,type GroupBy,type ColumnRestore,type DeliveryWarning} from "./data"
import "./style.css"
import {Desktops} from "./Desktops"
import {SplitSourceDialog,splitPathKey,type OpenSplitSource} from "./SplitSource"

// Native file handling is disabled for HTML column/row dragging. Never let
// a file dropped from Explorer replace the application in the WebView.
function preventFileNavigation(event:DragEvent){
 if(event.dataTransfer?.types.includes("Files"))event.preventDefault()
}
window.addEventListener("dragover",preventFileNavigation)
window.addEventListener("drop",preventFileNavigation)

type Feedback={message:string;failure?:boolean;path?:string}
type Popup={condition:number}|"versions"|"primary"|"options"|"history"|"aliases"|"help"|"more"|"main"|"detail"|"missing"|"suggestions"|"stats"|{edit:Hit}|{keys:Hit}
 |{hit:Hit;area:Area}|{sources:ExportSource[]}|{custom:TableData}|{collect:Choice;expanded?:Hit}
 |{delivery:DeliveryWarning;copyVisible?:()=>void}
 |{records:Hit[];checks:Compare[];revision:number;dbId:string}|{confirm:string;yes:()=>void;no?:()=>void}
const useNotice=create<{toast?:Feedback;show:(toast?:Feedback)=>void}>(set=>({show:toast=>set({toast})}))
const notify=(message:string)=>useNotice.getState().show({message})
const problem=(message:string)=>useNotice.getState().show({message,failure:true})
function Messages(){
 const {toast,show}=useNotice()
 useEffect(()=>{
  if(!toast)return
  const timer=setTimeout(()=>show(),toast.failure||toast.path?12000:3500)
  return ()=>clearTimeout(timer)
 },[toast])
 if(!toast)return null
 function open(reveal:boolean){
  invoke("open_export",{path:toast?.path,reveal}).catch(e=>problem(String(e)))
 }
 return <div role="status" className={"toast line"+(toast.failure?" failure":"")}>
  {toast.failure&&<TriangleAlert/>}<span>{toast.message}</span>
  {toast.path&&<><button onClick={()=>open(false)}>打开文件</button><button onClick={()=>open(true)}>所在文件夹</button></>}
  <button className="icon" aria-label="关闭提示" onClick={()=>show()}><X/></button>
 </div>
}
function SearchDesk(){
 const [library,choose]=useState<string|null>(),[settings,edit]=useState(false),[session,bump]=useState(1)
 const reload=useRef(()=>{})
 const [folders,reportFolders]=useState<string[]>([])
 // Import notifications are advisory. A comparison keeps its original snapshot
 // until the user explicitly refreshes this source in the active query library.
 const [imports,record]=useState<Record<string,number>>({})
 useEffect(()=>{
  const changed=(event:Event)=>{
   const path=(event as CustomEvent<string>).detail
   if(path)record(prev=>({...prev,[splitPathKey(path)]:Date.now()}))
  }
  window.addEventListener("split-db-changed",changed)
  return ()=>window.removeEventListener("split-db-changed",changed)
 },[])
 const [source,setSource]=useState<{db?:string;after?:()=>void}>()
 const addSource:OpenSplitSource=(db,after)=>setSource({db,after})
 function open(path:string|null){
  useNotice.getState().show();setSource(undefined);edit(false);reportFolders([]);choose(path);bump(v=>v+1)
 }
 useEvent("library-locked",()=>open(null))
 return <Desktops folders={folders} addSource={library?addSource:undefined}>
  {!!library&&<Workbench key={session} reportFolders={reportFolders} library={library} manage={()=>edit(true)} reload={reload} addSource={addSource} imports={imports}/>}
  {(!library||settings)&&<Settings key={"settings-"+session} library={library} close={()=>edit(false)} onLibrary={open} onRefresh={()=>reload.current()} addSource={addSource}/>}
  {!!library&&source&&<SplitSourceDialog library={library} initial={source.db} close={()=>setSource(undefined)} updated={message=>{
   setSource(undefined);reload.current();source.after?.();notify(message)
  }}/>}
  {!!library&&<Messages/>}
 </Desktops>
}
function zone(){return {choice:clearChoice(),group:"",filter:""}}
function Workbench({library,manage,reload,addSource,imports,reportFolders}:{reportFolders:(paths:string[])=>void;imports:Record<string,number>;library:string;manage:()=>void;reload:{current:()=>void};addSource:OpenSplitSource}){
 const d=useDesk(problem,notify)
 reload.current=d.refresh
 const {current,view,pref,stats,catalog,query,input,page,args,update,snapshots,resnap,action}=d
 useEffect(()=>reportFolders(stats.roots.filter(r=>r.enabled!==false&&!isSplitSource(r)).map(r=>r.path)),[stats.roots,reportFolders])
 const [fold,setFold]=useState({closed:false})
 const [popup,show]=useState<Popup>()
 const [mode,format]=useState<Mode>("excel"),[header,head]=useState(true),[source,origin]=useState(false)
 const [collection,collect]=useState(false),[area,focus]=useState<Area>("result")
 const [zones,set]=useState({pin:zone(),collection:zone()})
 const [batch,expand]=useState(false),[summaryData,summarize]=useState<Totals>()
 const [hidden,hide]=useState(0),[busy,working]=useState(false),[title,rename]=useState("")
 const [readingFile,reading]=useState<number>()
 const search=useRef<HTMLInputElement>(null),scroll=useRef<HTMLDivElement>(null)
 const anchors=useRef<Record<number,NonNullable<Board["anchors"]>>>({})
 anchors.current[current.id]??={}
 useEffect(()=>{
  if(!current.choice.ids.length)for(const k in anchors.current[current.id])delete anchors.current[current.id][k]
 },[current.choice])
 const batchDrafts=useRef<BatchDrafts>(new Map())
 const pendingReview=useRef<string[]>()
 const linkedPositions=useRef(new Map<number,Map<string,number>>())
 useEffect(()=>{
  for(const id of batchDrafts.current.keys())if(!d.tabs.some(t=>t.id===id))batchDrafts.current.delete(id)
  for(const id of linkedPositions.current.keys())if(!d.tabs.some(t=>t.id===id))linkedPositions.current.delete(id)
 },[d.tabs])
 if(view.lookup&&!linkedPositions.current.has(current.id))linkedPositions.current.set(current.id,new Map())
 const [undo,setUndo]=useState<{id:number;label:string;run:()=>void}>()
 const patch:typeof d.patch=changes=>{
  if(changes.columns||changes.masterColumns){
   const before={...changes.columns?{columns:pref.columns}:{},...changes.masterColumns?{masterColumns:pref.masterColumns??{}}:{}}
   setUndo({id:current.id,label:"列调整",run:()=>d.patch(before)})
  }
  d.patch(changes)
 }
 const apply:typeof d.apply=(next,...other)=>{
  if(next.query===query.query&&next.entries===query.entries&&next.linkedCell===query.linkedCell&&
   (next.filters!==query.filters||next.sort!==query.sort||next.filtersLocked!==query.filtersLocked||next.expandPrimary!==query.expandPrimary||next.sheetScope!==query.sheetScope)){
   setUndo({id:current.id,label:"范围或条件",run:()=>d.apply(query,true)})
  }
  d.apply(next,...other)
 }
 useEffect(()=>setUndo(undefined),[current.id,pref.dbId,query.query,query.entries,query.linkedCell])
 function revert(){
  if(!undo||undo.id!==current.id)return
  undo.run();setUndo(undefined);notify("已撤销"+undo.label)
 }
 const positions=useRef<Record<string,number[][]>>({})
 const close=()=>show(undefined)
 const common={close,pref,patch}
 const details={close,notify,problem,refresh:resnap}
 const choice=area==="result"?current.choice:zones[area].choice
 const count=choice.ids.length,pins=snapshots.pin,lists=snapshots.collection
 const pickedText=useMemo(()=>{
  const {rows,cells}=selectionCounts(choice)
  return cells?(rows?num(rows)+" 整行 + ":"")+num(cells)+" 格":num(rows)+" 行"
 },[choice])
 const hasPins=!!pins.length,docked=hasPins&&pref.layout!=="fold"
 const live=!!page&&!d.waiting&&!d.error
 useEffect(()=>{
  if(!pendingReview.current)return
  if(pendingReview.current!==query.entries||popup||batch){
   pendingReview.current=undefined
  }else if(live&&page?.main){
   pendingReview.current=undefined
   show("main")
  }
 },[live,page,query.entries,batch,popup])
 const complete=live&&page.total!==null
 const enabled=area!=="result"||live
 const scope:Scope={...scopes(query),sheetScope:query.sheetScope,history:query.history,onlineOnly:query.onlineOnly,visibleOnly:query.visibleOnly,searchFormulas:query.searchFormulas}
 const scoped=Object.values(scope).some(Boolean)
 const limited=!!(query.sheetScope?.length||query.workspaceId||query.fileId||query.sheet||query.block)
 const scopeName=query.sheetScope?.length?query.sheetScope.map(s=>s.sheet).join("、"):query.sheet||catalog.find(c=>c.fileId===query.fileId)?.file||stats.roots.find(r=>r.id===query.workspaceId)?.path
 function widen(){
  apply({...query,workspaceId:undefined,fileId:undefined,sheet:undefined,sheetScope:undefined,block:undefined},true)
 }
 function scopeApply(next:Scope){
  apply({...query,workspaceId:undefined,fileId:undefined,sheet:undefined,sheetScope:undefined,block:undefined,history:undefined,onlineOnly:undefined,visibleOnly:undefined,searchFormulas:undefined,...next},true)
 }
 const independent=!!page&&page.total!==null&&page.groups.length>1&&query.groupBy!=="union"
 const scopedSources=useMemo(()=>scopedCatalog(catalog,query),[catalog,query])
 const invalidSource=!!(query.workspaceId&&!stats.roots.some(r=>r.id===query.workspaceId)||query.fileId&&!scopedSources.length||query.sheetScope?.length&&new Set(scopedSources.map(s=>JSON.stringify([s.fileId,s.sheet]))).size<query.sheetScope.length)
 const outsideMain=query.primarySource&&!scopedSources.some(c=>c.fileId===query.primarySource!.fileId&&c.sheet===query.primarySource!.sheet&&query.primaryFields?.every(f=>c.headers.includes(f)))
 const fieldName=query.primaryFields?.join(" + ")
 function displayMode(groupBy:GroupBy){
  apply({...query,groupBy,filters:[],filtersLocked:undefined})
 }
 const filtered=(kind:Kind)=>{
  const z=zones[kind],needle=z.filter.trim().toLowerCase()
  return snapshots[kind].filter(h=>(!z.group||h.groupName===z.group)&&(!needle||[h.file,h.sheet,h.note,...h.values].some(v=>v?.toLowerCase().includes(needle))))
 }
 const marked=(kind:Kind,visibleOnly=false)=>snapshotDelivery(visibleOnly?filtered(kind):snapshots[kind],zones[kind].choice,pref.columns,false,kind)
 function snapshotTotals(kind:Kind,visibleOnly=false):Totals{
  const {rows,count,warning}=marked(kind,visibleOnly)
  return {...summary(rows),rows:count,warning:warning?.blocked?warning.message:undefined}
 }
 function restoreColumns({columns}:ColumnRestore){
  patch({columns});close();notify("列已恢复，请核对后重新复制或下载")
 }
 function zoneChange(k:Kind,v:Partial<ReturnType<typeof zone>>){
  set(prev=>({...prev,[k]:{...prev[k],...v}}));focus(k)
 }
 function select(c:Choice){
  if(area==="result")d.pick(c);else zoneChange(area,{choice:c})
 }
 const selectionArgs=(selected?:Choice,omitFilters=false)=>({...args,filters:omitFilters?undefined:args.filters,selection:d.selection(selected,omitFilters)})
 function task(job:()=>Promise<unknown>){
  if(busy)return
  working(true);action(()=>job().finally(()=>working(false)))
 }
 useEffect(()=>{
  if(!enabled||!count){summarize(undefined);hide(0);return}
  let alive=true
  async function calculate(){
   const totals=area==="result"?await engine<Totals>("summarize",selectionArgs(choice)):snapshotTotals(area,true)
   if(!alive)return
   hide(count-totals.rows)
   const full=totals.rows===count?totals:area==="result"?await engine<Totals>("summarize",selectionArgs(choice,true)):snapshotTotals(area)
   if(alive)summarize(full)
  }
  const t=setTimeout(()=>void calculate().catch(e=>{if(alive)problem(String(e))}),75)
  return ()=>{alive=false;clearTimeout(t)}
 },[choice,area,enabled,page,pref.columns,zones,snapshots])
 useEffect(()=>{
  if(!docked&&area==="pin"||!collection&&area==="collection")focus("result")
  if(pref.layout==="full"&&hasPins&&area==="result")focus("pin")
 },[area,collection,hasPins,pref.layout])
 useEffect(()=>{
  set(prev=>{
   const z={...prev}
   for(const kind of ["pin","collection"] as const){
    const group=prev[kind].group
    z[kind]={...z[kind],choice:pruneSnapshotChoice(z[kind].choice,snapshots[kind]),
      group:group&&(snapshots[kind].some(h=>h.groupName===group)||kind==="collection"&&pref.lists.includes(group))?group:""}
   }
   return z
  })
 },[snapshots])
 useEffect(()=>{
  const node=scroll.current
  if(!node||!page)return
  if(view.lookup){node.scrollTop=0;return}
  const key=[current.id,current.offset,JSON.stringify(query)].join("|")
  const nodes=()=>[node,...node.querySelectorAll<HTMLElement>(".sheet")]
  const restore=positions.current[key]
  if(restore)nodes().forEach((n,i)=>{const at=restore[i];if(at)n.scrollTo(at[0],at[1])})
  else node.scrollTop=0
  const save=()=>{positions.current[key]=nodes().map(n=>[n.scrollLeft,n.scrollTop])}
  node.addEventListener("scroll",save,true)
  return ()=>node.removeEventListener("scroll",save,true)
 },[current.id,current.offset,page?.queryId])
 const open:OpenSource=(hit,a,suite)=>{
  if(isSplitSource(hit)){inspect(hit,a);return}
  action(async()=>{notify(await invoke<string>("open_source",{id:hit.id,snapshot:a!=="result",suite}))})
 }
 function remember(h:Hit){d.remember();return {ids:[h.id],cells:{}}}
 function inspect(hit:Hit,a:Area){if(a==="result")d.remember();show({hit,area:a})}
 async function add(kind:Kind,sel:Choice,options:Record<string,unknown>={}){
  const reply=await engine<{added:number;skipped:number;conflicts?:{rowId:number;snapshotId:number}[]}>("add",{...selectionArgs(sel,true),kind,...options})
  if(kind==="pin"){
   if(!hasPins||pref.layout==="fold")patch({layout:"top"})
   if(reply.conflicts?.length===1&&!reply.added){
    const old=pins.find(p=>p.id===reply.conflicts![0].snapshotId)
    if(old)inspect(old,"pin")
   }
  }
  resnap();notify((kind==="pin"?"已固定 ":"已收集 ")+num(reply.added)+" 条"+(reply.skipped?"，跳过重复 "+num(reply.skipped)+" 条":""))
 }
 function pin(hit:Hit){
  close()
  if(!hit.pinned){task(()=>add("pin",remember(hit)));return}
  const old=findPinnedSnapshot(pins,hit)
  if(old){inspect(old,"pin");return}
  patch({layout:"top"});zoneChange("pin",{group:"",filter:""});resnap()
  problem("无法唯一确认这条图钉，已展开图钉区。请核对原表和快照内容。")
 }
 function check(records:Hit[]){
  if(d.progress||d.pending){problem("来源正在同步，请完成后再次核对");return}
  task(async()=>{
   const info=await engine<UI>("get")
   const version={dbId:pref.dbId,revision:info.revision}
   const checks=await engine<Compare[]>("check",{ids:records.map(h=>h.id),...version})
   show({records,checks,...version})
  })
 }
 function board(a:Area):Board{
  return {area:a,pref,patch,problem,notify,linkedScroll:a==="result"&&view.lookup?linkedPositions.current.get(current.id):undefined,items:a==="result"?page?.items??[]:filtered(a),choice:a==="result"?current.choice:zones[a].choice,
   pick:c=>{focus(a);if(a==="result")d.pick(c);else zoneChange(a,{choice:c})},
   open:h=>open(h,a),detail:h=>inspect(h,a),pin,collect:hit=>show({collect:remember(hit)})}
 }
 function dock(kind:Kind){
  const z=zones[kind]
  return <Snapshots board={board(kind)} all={snapshots[kind]} enabled={area===kind} {...{check,refresh:resnap,group:z.group,filter:z.filter}} close={()=>{collect(false);focus("result")}}
    choose={s=>zoneChange(kind,{group:s})} onFilter={s=>zoneChange(kind,{filter:s})}/>
 }
 const missingRows=page?.main?.filter(r=>r.status==="none").length??0
 const mainLabel="回填表（"+num(page?.main?.length??0)+" 行，含 "+num(missingRows)+" 条未命中）"
 function output(part?:"detail"|"main"|"all",subset?:ReviewSubset){
  if(subset){
   if(!live||!subset.inputRows.length||!query.entries||!part||part==="all")return
   show({sources:[{id:part,label:subset.label,rows:[],args:{...(part==="detail"?selectionArgs():args),part,inputRows:subset.inputRows}}]})
   return
  }
  const sources:ExportSource[]=[]
  function push(id:string,label:string,rows:Hit[],queryArgs?:Record<string,unknown>){
   if(rows.length||queryArgs)sources.push({id,label,rows,args:queryArgs})
  }
  if(live){
   if(current.choice.ids.length){
    const n=current.choice.ids.length
    push("selected","结果 · 已选全部 "+num(n)+" 行",[],selectionArgs(current.choice,true))
    if(query.filters?.length)push("selected-visible","结果 · 已选且通过筛选",[],selectionArgs(current.choice))
   }
   if(page?.total)push("all",(query.entries?"命中明细":"筛选后全部结果")+" · "+num(page.total)+" 行",[],selectionArgs())
   if(page?.main?.length&&query.mode==="reconcile")push("main",mainLabel,[],{...args,part:"main"})
   if(page?.detailCount)push("detail","按序明细 · "+num(page.detailCount)+" 行",[],{...selectionArgs(),part:"detail"})
  }
  for(const kind of ["pin","collection"] as const){
   if(snapshots[kind].length||area===kind)
    sources.push(...snapshotSources(kind,areaLabel[kind],snapshots[kind],filtered(kind),zones[kind].choice,pref.columns))
  }
  const i=part?sources.findIndex(s=>s.id===part):area==="result"?0:sources.findIndex(s=>s.id.startsWith(area))
  if(i>0)sources.unshift(...sources.splice(i,1))
  if(!sources.length){problem("请先查询或选择需要下载的数据");return}
  if(live&&query.filters?.length&&current.choice.ids.length){
   const n=current.choice.ids.length
   const selected=selectionArgs(current.choice)
   // A hidden result column can invalidate its selection. Check that scope
   // only when previewing it, independently of the pin and collection lists.
   const excluded=async()=>n-(await engine<Totals>("summarize",selected)).rows
   for(const scope of sources)if(scope.id==="selected"||scope.id==="selected-visible")scope.filteredOut=excluded
  }
  show({sources})
 }
 function copy(table:TableData,includeHeader:boolean,method:string="excel"){
  task(async()=>{
   await copyTable(table,method,includeHeader)
   close();notify("已复制 "+num(table.rows.length)+" 行")
  })
 }
 function copyCurrent(){
  if(!count||!enabled||busy)return
  async function deliver(data:Hit[]){
   if(!data.length)throw Error("当前筛选隐藏了全部选择，请放宽条件")
   const table=project(data,source,!!query.entries&&area==="result")
   if(mode==="custom"){show({custom:table});return}
   await copyTable(table,mode,header);notify("已复制"+areaLabel[area]+"区 "+num(data.length)+" 行")
  }
  async function run(all:boolean){
   if(area==="result")return deliver(await engine<Hit[]>("select",selectionArgs(choice,all)))
   const {rows,warning}=marked(area,!all)
   if(warning){
    show({delivery:warning,copyVisible:warning.blocked?undefined:()=>task(()=>deliver(rows))})
    return
   }
   await deliver(rows)
  }
  const next=()=>{
   if(area!=="result"&&(zones[area].filter||zones[area].group)){
    const ids=new Set(choice.ids)
    const kept=filtered(area).filter(h=>ids.has(h.id)).length
    if(kept<count){
     show({confirm:"已选 "+pickedText+"，通过筛选 "+num(kept)+" 行。继续全部会一并复制被筛除的 "+num(count-kept)+" 行。",yes:()=>task(()=>run(true)),no:kept?()=>task(()=>run(false)):undefined})
     return
    }
   }
   if(area==="result"&&query.filters?.length)show({confirm:"已选 "+pickedText+"，部分行可能已被筛除。是否包含被筛除行？",yes:()=>task(()=>run(true)),no:()=>task(()=>run(false))})
   else task(()=>run(true))
  }
  if(count>5000)show({confirm:"将复制 "+num(count)+" 行，可能需要较长时间。继续复制或改为下载？",yes:next,no:()=>output()})
  else next()
 }
 function singleInput(s:string){
  expand(false);focus("result")
  if(pref.layout==="full")patch({layout:"top"})
  if(query.entries){batchDrafts.current.delete(current.id);d.setQuery(s)}else d.type(s)
 }
 function reset(){batchDrafts.current.delete(current.id);singleInput("");d.setQuery("");search.current?.focus()}
 const lookup=view.lookup
 function enterLookup(){
  if(!catalog.length)return
  const available=scopedCatalog(catalog,query)
  if(!available.length||query.sheetScope?.some(ref=>!available.some(s=>s.fileId===ref.fileId&&s.sheet===ref.sheet)))
   return problem("原检索范围中有工作表不可用，请在左侧重新选择工作表。")
  d.create(lookupView(query,catalog,pref));expand(false);focus("result")
  if(pref.layout==="full"||pref.layout==="right")patch({layout:"fold"})
 }
 const linked=lookup?{lookup,query,catalog,pref,patch,notify,problem,revision:d.catalogRevision,page,change:(q:Query,next:Lookup)=>{
  apply(q,true,false,next);focus("result")
  if(pref.layout==="full")patch({layout:"fold"})
 }}:undefined
 function focusInput(){
  const el=lookup?document.querySelector<HTMLInputElement>(".lookup-source input"):search.current
  el?.focus();el?.select()
 }
 useEffect(()=>{
  function keys(e:KeyboardEvent){
   if(!document.querySelector(".query-host:not([hidden])")||popup==="versions"||document.querySelector("dialog[open]")||e.isComposing)return
   const key=e.key.toLowerCase()
   if(e.defaultPrevented)return
   if(key==="escape"){
    if(batch)expand(false)
    else if((e.target as HTMLElement)?.closest?.(".results .sheet"))focusInput()
    else select(clearChoice())
    return
   }
   if(!(e.ctrlKey||e.metaKey))return
   if(key==="z"&&!e.shiftKey&&undo&&!((e.target as HTMLElement)?.closest?.("textarea,input:not([type=checkbox]),[contenteditable=true]"))){e.preventDefault();revert();return}
   if(key==="k"||key==="f"){e.preventDefault();focusInput();return}
   if(key==="t"){e.preventDefault();if(e.shiftKey)d.restore();else d.create();focusInput();return}
   if(key!=="c"||!count||window.getSelection()?.toString())return
   if((e.target as HTMLElement).closest("input:not([type=checkbox]),textarea,[contenteditable=true]"))return
   e.preventDefault();copyCurrent()
  }
  window.addEventListener("keydown",keys)
  return ()=>window.removeEventListener("keydown",keys)
 })
 const running=d.running||busy
 const theme=({system:"跟随系统",light:"浅色",dark:"深色"})[pref.theme]
 const copyMode=mode==="card"||mode==="markdown"
 const currentTotal=page?.total
 const [dismissed,dismiss]=useState<Record<string,number>>({})
 const changedSource=stats.roots.find(r=>isSplitSource(r)&&r.enabled!==false&&
   imports[splitPathKey(r.path)]>Math.max(r.lastScanMs??0,dismissed[r.path]??0))
 const hasFolders=stats.roots.some(r=>!isSplitSource(r)&&r.enabled!==false)
 const issues=stats.issues
 const counts=issues.reduce((acc,s)=>{
  const name=/密码|加密/.test(s)?"需密码":/占用|锁定/.test(s)?"占用":/离线|不可达|不存在|断开/.test(s)?"离线":"读取失败"
  acc[name]=(acc[name]||0)+1;return acc
 },{} as Record<string,number>)
 const issueText=Object.entries(counts).map(([k,n])=>k+" "+n).join("　")
 const disabled=busy||!enabled||!count
 function openMore(){rename(view.title);show("more")}
 function switchCollection(){
  collect(!collection);focus(collection?"result":"collection")
  if(!collection&&pref.layout==="full")patch({layout:"top"})
 }
 function runQuery(){
  if(!d.ime){d.setQuery(input,true);expand(false);focus("result")}
 }
 function exportDone(path:string,n:number){
  close();useNotice.getState().show({message:"已保存 "+num(n)+" 行至 "+basename(path),path})
 }
 if(!d.loaded)return <div className="center boot"><Brand/>{d.startup?<><p className="error">{d.startup}</p><button onClick={manage}>检查资料库</button></>:<p>正在打开资料库…</p>}</div>
 return <main className="desk">
  <div className="line global">
   {lookup?<LookupHeading lookup={lookup} query={query} catalog={catalog} exit={()=>{d.remove(current);focus("result")}}/>:<>
   <div className="line input grow">
    <Search/><input ref={search} autoFocus aria-label="搜索表格" placeholder={query.entries?"当前为批量结果，输入关键词切回单搜":"搜索客户、合同号或项目 · Ctrl + K"} value={input}
     onCompositionStart={()=>d.composing(true)} onCompositionEnd={()=>d.composing(false)}
     onChange={e=>singleInput(e.target.value)} title="按 ↓ 进入结果，空格勾选，Esc 回到搜索框"
     onKeyDown={e=>{
      if(d.ime||e.nativeEvent.isComposing||e.keyCode===229)return
      if(e.key==="Enter")runQuery()
      if(e.key==="ArrowDown"&&!d.waiting){
       const first=scroll.current?.querySelector<HTMLInputElement>(".sheet tbody .lead input")
       if(first){e.preventDefault();first.focus();focus("result")}
      }
     }}/>
    {(input||query.entries)&&<button className="icon" title="清空查询" onClick={reset}><X/></button>}
    <button className="icon" title="搜索语法" onClick={()=>show("help")}><CircleHelp/></button>
   </div>
   <button className={batch||query.entries?"active":""} onClick={()=>expand(!batch)}><ListChecks/>批量查询</button>
   <button onClick={enterLookup} disabled={!catalog.length} title="选择主表，点击单元格查询其他工作表"><SquareSplitHorizontal/>左右联查</button>
   <button className={scoped?"active":"bare"} title="搜索范围与匹配方式" onClick={()=>show("options")}><SlidersHorizontal/>范围</button>
   <button className="icon" title="历史与收藏" onClick={()=>show("history")}><Clock/></button>
   </>}
   <button onClick={()=>show("versions")} disabled={!hasFolders} title="按时间对比多份文件，查看单元格变更"><GitCompareArrows/>多版本对比</button>
   <button className="icon" title="增量同步文件夹，拆分库快照需单独刷新" disabled={d.pending||!!d.progress||!hasFolders} onClick={()=>action(()=>d.scan())}><RefreshCw className={d.pending||d.progress?"spin":""}/></button>
   <button title="资料库与工作区设置" className="icon" onClick={manage}><Settings2/></button>
  </div>
  <div className="line shortcuts">
   {linked?<LookupTools key={current.id} {...linked}/>:<>
   {pref.treeHidden&&<button className="bare" title="展开工作表导航" onClick={()=>patch({treeHidden:false})}><PanelLeftOpen/>工作表</button>}
   <QuickBar pref={pref} input={input} edit={condition=>show({condition})} apply={s=>{singleInput(s);search.current?.focus()}}/>
   <button className="icon" title="别名与词典" onClick={()=>show("aliases")}><BookOpenText/></button>
   {scoped&&<button className="bare accent" title={"取消搜索范围 · "+(scopeName||"已限定范围")} onClick={()=>scopeApply({})}><span className="clip">{scopeName?"只搜 "+scopeName:"取消范围"}</span><X/></button>}
   </>}
   {!query.filters?.length&&query.sort&&<button className="bare accent" onClick={()=>apply({...query,sort:undefined})}>清除排序<X/></button>}
   <select aria-label="展示方式" title="切换展示方式会清除原分组的列筛选" value={query.groupBy} onChange={e=>displayMode(e.target.value as GroupBy)}>
    <option value="sheet">按来源独立展示</option><option value="schema">相同表头合并</option><option value="union">全部合并展示</option>
   </select>
   {!lookup&&<button className={fieldName?"active":"bare"} title={"主字段对照"+(fieldName?" · "+fieldName:"")+(query.primarySource?" · 主表 "+query.primarySource.sheet:"")} onClick={()=>show("primary")}><KeyRound/><span className="clip">{fieldName||"主字段对照"}</span></button>}
   <span title="只折叠所有字段和值都相同的记录，保留主表行。隐藏列也参与判断。"><Tick label="整行去重" v={query.dedup==="row"} change={v=>apply({...query,dedup:v?"row":undefined},true)}/></span>
   <button className="bare" onClick={()=>update({view:{...view,compact:!view.compact}})}><Table2/>{view.compact?"分组表格":"紧凑摘要"}</button>
   <button className="icon" title="更多操作" onClick={openMore}><Ellipsis/></button>
  </div>
  {!!query.filters?.length&&<ActiveFilters key={current.id} query={query} apply={q=>apply(q)} page={page} enhancements={pref.enhancements} canLock={!lookup}/>}
  {batch&&!lookup&&<BatchPanel drafts={batchDrafts.current} tabId={current.id} catalog={scopedSources} key={current.id} {...common} close={()=>expand(false)} initial={query.entries?query:undefined}
   sourceQuery={query.entries?query.withinQuery??"":input} filterCount={query.filters?.length??0} changeScope={()=>show("options")}
   sourceName={[scopeName||"全部文件",query.visibleOnly&&"只查可见",query.onlineOnly&&"仅在线",query.history&&"含历史"].filter(Boolean).join(" · ")} run={(b,keepFilters)=>{
   pendingReview.current=b.mode==="reconcile"?b.entries:undefined
   apply({...single(query,""),...b,filters:keepFilters?query.filters:undefined,filtersLocked:keepFilters?query.filtersLocked:undefined},true);expand(false);focus("result")
   if(pref.layout==="full")patch({layout:"top"})
  }}/>}
  <div className="line tabs">
   <div className="line grow tabstrip">{d.tabs.map(t=><div key={t.id} className={"line tab"+(current===t?" selected":"")}>
    <button className="bare" title={t.view.title} onClick={()=>{d.navigate(t);expand(false);focus("result")}} onDoubleClick={openMore}><span className="clip">{t.dirty?"• ":""}{t.view.title}</span></button>
    <button title="关闭此标签" className="icon" onClick={()=>d.remove(t)}><X/></button>
   </div>)}
   <button className="icon" title="新建查询 Ctrl+T" onClick={()=>{d.create();expand(false);focusInput()}}><Plus/></button></div>
   {undo&&undo.id===current.id&&<button className="bare" title={"撤销"+undo.label+" · Ctrl+Z"} onClick={revert}><Undo2/>撤销</button>}
   <button title="复制标签页" className="icon" onClick={()=>d.create(view)}><Files/></button>
   <button disabled={!d.closed} title="恢复上个关闭标签" className="icon" onClick={d.restore}><Clock/></button>
   <button className={"bare"+(docked?" accent":"")} disabled={!hasPins} onClick={()=>patch({layout:docked?"fold":"top"})}><Pin/>图钉 {pins.length}</button>
  </div>
  {d.progress?<div className="line coverage">
   <RefreshCw className="spin"/><strong>正在同步　{d.progress.done} / {d.progress.total}</strong>
   <progress max={d.progress.total||1} value={d.progress.done}/><span className="grow clip">{d.progress.file}</span>
   <button className="bare" onClick={()=>action(()=>invoke("admin",{op:"cancel",args:{}}))}>取消同步</button>
  </div>:!!(issues.length||page?.warnings?.length||invalidSource)&&<button className="notice clip" onClick={invalidSource&&!lookup?()=>show("options"):manage}><TriangleAlert/>
   {invalidSource?"当前来源已失效，请重新绑定":(page?.warnings?.[0]||"仅在已读取范围内查询")+"　"+issueText}
  </button>}
  {changedSource&&<div className="line coverage" role="status">
   <Database/><span className="grow clip" title={changedSource.path}>{basename(changedSource.path)} 已导入新明细，当前查询仍使用上次快照。</span>
   <button disabled={d.pending||!!d.progress} onClick={()=>addSource(changedSource.path)}>刷新快照</button>
   <button className="bare" onClick={()=>dismiss({...dismissed,[changedSource.path]:imports[splitPathKey(changedSource.path)]})}>暂不刷新</button>
  </div>}
  <div className="line actions">
   <strong className="clip" title={areaLabel[area]+" · 已选 "+pickedText}>{areaLabel[area]} · 已选 {pickedText}</strong>
   {!!count&&<button className="icon" title="清空当前选择" onClick={()=>select(clearChoice())}><X/></button>}
   {area==="result"&&<>
    <button className="bare" disabled={!complete||!page?.total||busy} title="选择所有页面" onClick={()=>task(async()=>select({ids:await engine<number[]>("ids",args),cells:{}}))}>全选</button>
    <button className="bare" disabled={disabled} onClick={()=>task(()=>add("pin",choice))}><Pin/>钉住</button>
    <button className="bare" disabled={disabled} onClick={()=>show({collect:choice})}><FolderPlus/>收集</button>
   </>}
   <div className="grow"/>
   <select aria-label="复制方式" value={mode} onChange={e=>format(e.target.value as Mode)}>
    <option value="excel">Excel / WPS</option><option value="card">微信 / 钉钉 / 飞书</option><option value="markdown">Markdown</option><option value="custom">自定义</option><option value="plain">纯文本</option>
   </select>
   <label><input type="checkbox" disabled={copyMode} checked={copyMode||header} onChange={e=>head(e.target.checked)}/>表头</label>
   <Tick v={source} label="来源" change={origin}/>
   <button disabled={disabled} title="复制当前选区 Ctrl+C" onClick={copyCurrent}><Copy/>复制</button>
   {!(area==="result"&&query.mode==="reconcile"&&page?.main?.length&&!count)&&<button disabled={busy||!pins.length&&!lists.length&&!page?.total&&!page?.main?.length} className="primary" onClick={()=>output()}><Download/>{query.mode==="reconcile"&&area==="result"&&count?"下载选中":"下载新表"}</button>}
  </div>
  {query.entries&&page&&<div className="line batchbar">
   <strong>{query.mode==="reconcile"?"按序回填":"批量检索"}</strong>
   {query.withinQuery&&<button className="within" title={"编辑限定条件 · "+query.withinQuery} onClick={()=>expand(true)}><span className="clip">限定 {query.withinQuery}</span></button>}
   <small>输入 {page.inputRows} 行　去重 {page.uniqueCount} 词　命中 {page.matchedKeywords?.length} 词　来源 {currentTotal} 行</small>
   <button className="bare accent" onClick={()=>show("missing")} disabled={!live||!page.unmatchedKeywords?.length}>未命中 {page.unmatchedKeywords?.length} 词</button>
   {query.mode==="reconcile"&&<button className="bare accent" disabled={!live} onClick={()=>show("main")}>回填主表</button>}
   <button className="bare accent" disabled={!live||!page.detailCount} onClick={()=>show("detail")}>按序明细 {page.detailCount} 行</button>
    {query.mode==="reconcile"&&!!page.main?.length&&<>
     <button disabled={busy||!live} className="primary" onClick={()=>output("main")}>下载{mainLabel}</button>
     <button disabled={busy||!live||!page.total} onClick={()=>output("all")}>下载命中明细（{num(page.total??0)} 行）</button>
    </>}
   <div className="grow"/><button className="icon" title="退出批量结果" onClick={()=>{singleInput(query.withinQuery??"");expand(false);search.current?.focus()}}><X/></button>
  </div>}
  <div className={"workarea"+(linked?" linked-work":"")}>
   {!(hasPins&&pref.layout==="full")&&(linked?<LookupPane key={current.id} {...linked}/>:!pref.treeHidden&&!!stats.roots.length&&<SheetTree {...{catalog,page,query,readingFile}}
    rereadDisabled={busy||d.pending||!!d.progress||d.catalogRevision===undefined}
    reread={file=>task(async()=>{
     reading(file.id)
     try{notify(await rereadFile(file,{dbId:pref.dbId,revision:d.catalogRevision},engine,d.refresh))}
     finally{reading(undefined)}
    })}
    apply={q=>{apply(q,true);focus("result")}} close={()=>patch({treeHidden:true})}/>)}
  <div className={"stage"+(hasPins&&pref.layout==="right"?" side":"")} style={{"--pin-pane":pref.pinWidth+"%"} as React.CSSProperties}>
   {hasPins&&dock("pin")}
   {(!hasPins||pref.layout!=="full")&&<div className="workspace grow">
    <div className="line resultbar">
     <button className={"bare"+(area==="result"?" accent":"")} onClick={()=>focus("result")}>{lookup?"联查结果":query.query||query.entries?"查询结果":"全部记录"}　{page&&page.total!==null?num(page.total)+" 行":""}</button>
     {lookup&&<><small title="Ctrl+C 按工具栏设置复制">点单元格复制值 · Ctrl+C 按设置复制</small>
      <button className="bare" onClick={()=>{linkedPositions.current.get(current.id)?.clear();scroll.current?.querySelectorAll(".sheet").forEach(el=>el.scrollLeft=0)}}>回到首列</button></>}
     {!lookup&&!query.entries&&fieldName&&<><small>{query.expandPrimary?"同主字段补入 "+num(page?.supplementCount??0)+" 行":"只比当前命中"}</small>
      {!!query.query.trim()&&<button className="bare accent" title={"匹配全部非空主字段 · "+fieldName+" · 保留所选来源与列筛选"} onClick={()=>apply({...query,expandPrimary:!query.expandPrimary},true)}>{query.expandPrimary?"仅看直接命中":"按"+(fieldName.includes("编码")?"编码":"主字段")+"补齐明细"}</button>}</>}
     {lookup&&<Tick label="忽略全空列" v={!!pref.lookupHideEmpty} change={v=>patch({lookupHideEmpty:v})}/>}
     {running&&<button className="bare" onClick={d.cancel}><RefreshCw className="spin"/>取消</button>}
     {page&&page.suggestionCount>0&&<button className="bare accent" onClick={()=>show("suggestions")}>查看扩展匹配 {page.suggestionCount} 条</button>}
     {query.dedup&&complete&&<small>已折叠 {num(page.duplicates??0)} 行</small>}
     {query.primarySource&&<button className={"bare main-source"+(outsideMain?" warn":"")} title="调整主表与主字段" onClick={()=>show("primary")}><span className="clip">{outsideMain?"主表不在当前范围":"主表 · "+query.primarySource.sheet}</span></button>}
     <div className="grow"/>
     {independent?<><small>{num(page.groups.length)} 组</small><button className="bare" onClick={()=>setFold({closed:false})}>展开全部</button><button className="bare" onClick={()=>setFold({closed:true})}>折叠全部</button></>:<>
     {page&&<small>{page.items.length?num(current.offset+1)+"–"+num(current.offset+page.items.length):"0"} / {page.total===null?"统计中":num(page.total)}</small>}
     <button className="icon" title="上一页" disabled={!current.offset||running} onClick={()=>d.flip(Math.max(0,current.offset-d.pageLimit))}><ChevronLeft/></button>
     <button className="icon" title="下一页" disabled={!page?.hasMore||running} onClick={()=>d.flip(current.offset+d.pageLimit)}><ChevronRight/></button></>}
    </div>
    <div className="results" aria-busy={d.waiting} ref={scroll} onMouseDown={()=>focus("result")}>
     {d.error?<div className="center"><TriangleAlert/><h2>本次查询未完成</h2><p className="error">{d.error}</p><button onClick={()=>apply(query,true)}>刷新查询</button></div>:
     page?.items.length?<Results key={current.id} anchors={anchors.current[current.id]} {...board("result")} query={query} page={page} fold={fold}
      groupPage={independent?async(group,offset,size=limit)=>(await engine<Page>(query.entries?"batch":"search",{...args,group,offset,limit:size,quick:!query.entries,itemsOnly:true,screenId:page?.screenId})).items:undefined}
      compact={view.compact} hideSource={current.hideSource} change={q=>apply(q)} allIds={group=>engine<number[]>("ids",{...args,group})}/>:
     lookup?<div className="center">
      <MousePointerClick/><h2>{!query.linkedCell?"点击左侧单元格开始联查":running?"正在联查…":"未找到相应记录"}</h2>
      <p>{!query.linkedCell?"点击主表列头筛选行，点击单元格自动查找其他表中的对应列。":"列名不一致时，可点上方目标列按钮手动指定一列或多列。也可以切换为包含匹配。"}</p>
     </div>:
     !stats.roots.length&&!running&&!d.progress?<div className="center">
      <FolderPlus/><h2>添加查询来源</h2>
      <p>选择本机 Excel 或 CSV 文件夹，也可加入拆分库的只读快照。<br/>两种来源可以一起搜索、左右联查和批量比对。</p>
      <div className="line">
       <button className="primary" disabled={d.pending} onClick={()=>action(()=>d.scan(true))}><Plus/>添加文件夹</button>
       <button disabled={d.pending} onClick={()=>addSource()}><Database/>添加拆分库（只读）</button>
      </div>
     </div>:<div className="center">
      <FileSearch/><h2>{running||d.waiting?"正在检索…":d.progress?"正在读取表格…":"没有匹配的记录"}</h2>
      {!running&&!d.waiting&&!d.progress&&<><p>{limited?"当前只搜 "+(scopeName||"已选工作表"):"请检查关键词和列筛选。"}{query.filters?.length?" 仍有 "+query.filters.length+" 个列筛选条件。":""}</p>
       {limited&&<button className="primary" onClick={widen}><span className="clip">保留{query.entries?"批量清单":query.query||"条件"}，搜索全部工作表</span></button>}
       <div className="line"><button onClick={()=>show("options")}>调整范围</button><button onClick={()=>apply({query:"",groupBy:query.groupBy},true,false,undefined,true)}>清空关键词和条件</button></div></>}
     </div>}
    </div>
   </div>}
   {collection&&dock("collection")}
  </div>
  </div>
  <div className="line totalsBar">
   <button className={"bare"+(collection?" active":"")} title="展开或收起收集区" onClick={switchCollection}><FolderPlus/>收集清单　{num(lists.length)}</button>
   {area!=="result"&&<button className="bare" onClick={()=>{if(pref.layout==="full")patch({layout:"top"});focus("result")}}>返回结果区</button>}
   <div className="grow"/>
   {count>0&&summaryData?<button className="bare clip" title="查看全部统计" onClick={()=>show("stats")}>
    <Activity/>{areaLabel[area]} · 已选 {pickedText}{hidden>0&&<span className="warn">其中 {num(hidden)} 行被筛除</span>}
    {summaryData.warning?<span className="warn clip">{summaryData.warning}</span>:<span className="clip">{summaryData.sources} 个来源　非空 {num(summaryData.nonEmpty)}　数值 {num(summaryData.numericCount)}
     {summaryData.byUnit.length===1?"　合计 "+num(summaryData.byUnit[0].sum)+"　平均 "+num(summaryData.byUnit[0].average)+" "+summaryData.byUnit[0].unit:
      summaryData.byUnit.length>1?"　查看 "+summaryData.byUnit.length+" 组统计":""}</span>}</button>:
    <small className="clip">{area==="result"&&"单击复制 · 右键菜单 · "}拖动选区 · Shift 连选 · Ctrl 追加 · 双击打开原表或快照详情</small>}
  </div>
  <footer className="line">
   <button className="bare" onClick={manage} title={library}><Database/><span className="clip">{basename(library)}</span></button>
   <button className="bare" onClick={manage}>{stats.files} 个文件 · {num(stats.rows)} 行 · {issues.length?issues.length+" 项待处理":"来源管理"}</button>
   <button className="bare accent" disabled={d.pending||!!d.progress} title="添加只读拆分库或手动刷新快照" onClick={()=>addSource()}><Database/>拆分库</button>
   <small className="clip">{d.stamp>0&&"最近同步　"+new Date(d.stamp).toLocaleString("zh-CN",{hour12:false})}</small>
   <div className="grow"/>
   {page?.cache&&<small role="status" title={"完整查询用时 "+page.tookMs+" ms"}>{{hit:"Redis 命中",stored:"已缓存到 Redis",large:"结果页过大 · SQLite",offline:"Redis 不可用 · SQLite",busy:"SQLite"}[page.cache]}</small>}
   {page&&<small>首屏 {d.ms} ms · {currentTotal===null?"统计中":num(currentTotal??0)+" 行"}</small>}
   <button className="bare" title="切换主题" onClick={()=>patch({theme:pref.theme==="system"?"light":pref.theme==="light"?"dark":"system"})}><SunMoon/>{theme}</button>
   <button className="icon" title="锁定资料库" onClick={()=>action(()=>invoke("admin",{op:"lock",args:{}}))}><LockKeyhole/></button>
  </footer>
  {popup==="versions"&&<Versions sync={()=>d.scan()} syncing={!!d.progress||d.pending} dbId={pref.dbId} revision={d.catalogRevision} close={close} scope={query.sheetScope}/>}
  {popup==="help"&&<Modal title="搜索语法与快捷键" close={close}><SyntaxHelp/></Modal>}
  {popup==="primary"&&<PrimaryDialog {...{query,catalog,close}} apply={q=>{apply(q,true);close();focus("result");if(pref.layout==="full")patch({layout:"top"})}}/>}
  {popup==="options"&&<SearchOptions {...common} {...{stats,catalog,scope,apply:scopeApply}}/>}
  {popup==="aliases"&&<AliasDialog {...common} {...{stats,catalog}}/>}
  {popup==="history"&&<History {...common} current={query.entries?undefined:view} replay={v=>{d.create(v);expand(false)}}/>}
  {popup==="stats"&&summaryData&&<Modal title="当前选择统计" close={close}>
   {summaryData.warning?<p className="warn">{summaryData.warning}</p>:<p>共 {summaryData.rows} 行，来自 {summaryData.sources} 个表块。{summaryData.nonEmpty} 个非空单元格，{summaryData.numericCount} 个数值。</p>}
   <table><thead><tr><th>单位</th><th>个数</th><th>合计</th><th>平均</th></tr></thead>
    <tbody>{summaryData.byUnit.map(t=><tr key={t.unit}><td>{t.unit||"未标注"}</td><td>{t.count}</td><td>{t.sum}</td><td>{t.average}</td></tr>)}</tbody></table>
  </Modal>}
  {popup==="more"&&<Modal title="当前标签与工具" close={close}>
   <div className="stack">
    <div className="line"><Text value={title} onChange={rename} placeholder="自定义标签名称"/><button disabled={!title.trim()} onClick={()=>{update({view:{...view,title:title.trim()},renamed:true});close()}}>重命名</button></div>
    <Tick label="收起表格来源列" v={current.hideSource} change={hideSource=>update({hideSource})}/>
    <button onClick={()=>show("aliases")}><BookOpenText/>字段别名、企业简称与自定义拼音</button>
    <button onClick={()=>{close();action(()=>d.scan(true))}} disabled={d.pending||!!d.progress}><FolderPlus/>添加文件夹</button>
    <button onClick={()=>{close();manage()}}><Settings2/>管理资料库与来源</button>
    <button onClick={()=>show("help")}><CircleHelp/>搜索语法与快捷键</button>
   </div>
  </Modal>}
  {popup==="suggestions"&&page&&<Extended key={page.queryId} args={args} offset={current.offset} initial={page.suggestions}
   count={page.suggestionCount} close={close} confirm={h=>show({collect:remember(h),expanded:h})}/>}
  {(popup==="detail"||popup==="main"||popup==="missing")&&page&&query.entries&&<BatchResults columns={d.selection().columns} key={page.queryId} page={page} query={query} close={close} copy={copy} initial={popup} disabled={busy||!live} save={output}/>}
  {popup&&typeof popup==="object"&&<>
   {"condition" in popup&&<QuickEditor pref={pref} index={popup.condition} input={input} close={close}
    save={async items=>{await d.saveConditions(items);notify("已保存快捷条件")}}/>}
   {"edit" in popup&&<SheetEditor path={popup.edit.path} sheet={popup.edit.sheet} close={close} onRefresh={d.refresh}/>}
   {"keys" in popup&&<KeyDialog hit={{...popup.keys,headers:popup.keys.meta?.originalHeaders??popup.keys.headers}} close={close} done={d.refresh}/>}
   {"records" in popup&&<CheckList {...popup} {...details} open={open} refresh={(before,next,mappings)=>{
    const kind=before.pinned?"pin":"collection"
    set(prev=>({...prev,[kind]:{...prev[kind],choice:remapSnapshotChoice(prev[kind].choice,before.id,next.headers,mappings)}}))
    resnap()
   }}/>}
   {"hit" in popup&&<Detail {...details} {...popup} open={open} pin={()=>pin(popup.hit)} collect={()=>show({collect:remember(popup.hit)})} edit={()=>show({edit:popup.hit})} keys={()=>show({keys:popup.hit})}/>}
   {"sources" in popup&&<ExportDialog {...popup} source={source} restoreColumns={restoreColumns} close={close} onSaved={exportDone}/>}
   {"delivery" in popup&&<Modal title={popup.delivery.blocked?"请先恢复可交付字段":"部分字段已隐藏"} close={close}>
    <p role="alert" className="warn path">{popup.delivery.message}</p>
    <div className="buttons"><button onClick={close}>取消</button>
     {popup.copyVisible&&<button onClick={()=>{close();popup.copyVisible?.()}}>仅复制可见字段</button>}
     {popup.delivery.restore&&<button className="primary" onClick={()=>restoreColumns(popup.delivery.restore!)}>{popup.delivery.restore.label}</button>}
    </div>
   </Modal>}
   {"custom" in popup&&<CustomCopy {...common} table={popup.custom} apply={spec=>copy(popup.custom,header,spec.pattern?"template:"+spec.pattern:"delimiter:"+spec.separator)}/>}
   {"collect" in popup&&<Collect selection={popup.collect} expanded={popup.expanded} args={args} lists={lists} names={pref.lists} close={close}
    save={async(groupName,note,collectionConflict)=>{
     await add("collection",popup.collect,{groupName,note,collectionConflict,confirmedSuggestionIds:popup.expanded?[popup.expanded.id]:[]})
     if(!pref.lists.includes(groupName))patch({lists:[...pref.lists,groupName]})
     close()
    }}/>}
   {"confirm" in popup&&<Modal title="确认操作范围" close={close}>
    <p>{popup.confirm}</p>
    <div className="buttons"><button onClick={close}>取消</button>
     {popup.no&&<button onClick={()=>{close();popup.no?.()}}>{popup.confirm.includes("下载")?"下载新表":"仅当前可见"}</button>}
     <button className="primary" onClick={()=>{close();popup.yes()}}>继续全部</button>
    </div>
   </Modal>}
  </>}
 </main>
}

function Extended({args,offset,initial,count,close,confirm}:{args:Query;offset:number;initial:Hit[];count:number;close:()=>void;confirm:(h:Hit)=>void}){
 const [at,go]=useState(0),[rows,show]=useState<Hit[]>([])
 const [error,fail]=useState("")
 useEffect(()=>{
  if(offset===at){show(initial);return}
  let live=true
  engine<{suggestions:Hit[]}>("search",{...args,offset:at,limit}).then(p=>{if(live)show(p.suggestions)}).catch(e=>{if(live)fail(String(e))})
  return ()=>{live=false}
 },[at])
 const flip=(n:number)=>{show([]);fail("");go(n)}
 return <Modal title="扩展匹配 · 请逐条确认" close={close} wide>
  <p>以下记录未计入命中结果。请核对名称与业务编号后再收集。</p>
  <div className="buttons">
   <small>{rows.length?at+1+"–"+(at+rows.length)+" / "+count:"读取中…"}</small>
   <button disabled={!at} onClick={()=>flip(at-limit)}>上一页</button>
   <button disabled={at+limit>=count} onClick={()=>flip(at+limit)}>下一页</button>
  </div>
  {error&&<p className="error">{error}</p>}
  {rows.map(h=><div className="review" key={h.id}>
   <div className="line"><strong>{h.file} / {h.sheet} · {address(h)}</strong><small className="grow clip">{h.reasons.join("、")}</small>
    <button onClick={()=>confirm(h)}>确认并收集</button>
   </div>
   <p>{h.headers.map((c,i)=>c+" "+h.values[i]).join("　")}</p>
  </div>)}
 </Modal>
}

function Collect({selection,expanded,args,names,lists,close,save}:{selection:Choice;expanded?:Hit;args:Query;names:string[];lists:Hit[];close:()=>void;save:(group:string,note:string,conflict:string)=>Promise<void>}){
 const groups=distinct([...names,...lists.map(h=>h.groupName)])
 const [name,target]=useState(groups[0]||"默认清单"),[note,type]=useState(""),[conflict,pick]=useState("skip")
 const [error,fail]=useState(""),[pending,wait]=useState(false),[incoming,preview]=useState<Hit[]>()
 const old=lists.filter(h=>h.groupName===name.trim())
 useEffect(()=>{
  if(expanded){preview([expanded]);return}
  if(!lists.length){preview([]);return}
  engine<Hit[]>("select",{...args,filters:undefined,selection:{ids:selection.ids}}).then(preview).catch(e=>fail(String(e)))
 },[])
 const duplicates=(incoming??[]).flatMap(h=>{
  const prev=old.find(o=>h.path===o.path&&h.sheet===o.sheet&&h.block===o.block&&
    (h.keyColumns.length?h.keyColumns.every(c=>getValue(h,c)&&getValue(h,c)===getValue(o,c)):h.row===o.row))
  if(!prev)return []
  const diffs=distinct([...h.headers,...prev.headers]).filter(c=>getValue(h,c)!==getValue(prev,c))
  return diffs.length?[{prev,h,diffs}]:[]
 })
 async function submit(){
  wait(true)
  try{await save(name.trim(),note,conflict)}catch(e){fail(String(e));wait(false)}
 }
 return <Modal title={"加入收集 · "+selection.ids.length+" 行"} close={close}>
  <div className="stack">
   <div className="line"><Pick label="已有清单" values={groups} value={name} set={target}/><Text value={name} onChange={target} placeholder="可输入新清单名称"/></div>
   <Text value={note} onChange={type} placeholder="为本次收集添加备注"/>
   <p>保留完整快照，默认交付当前选中的字段。再次收集同一记录时</p>
   {duplicates.length>0&&<div className="previewtable">
    <p className="warn">同一标识下有不同值。跳过保留旧版，另存可同时保留两版。</p>
    {duplicates.map(({prev,h,diffs})=><div key={h.id}><strong>{h.file} · {address(h)}</strong>
     {diffs.map(c=><p key={c}>{c}　{getValue(prev,c)||"空"} → {getValue(h,c)||"空"}</p>)}
    </div>)}
   </div>}
   <select value={conflict} onChange={e=>pick(e.target.value)}><option value="skip">跳过重复</option><option value="appendFields">补充选中字段，遇不同值跳过</option><option value="saveCopy">另存一份</option></select>
   {error&&<p className="error">{error}</p>}
   <div className="buttons"><button onClick={close}>取消</button><button className="primary" disabled={!name.trim()||pending||!incoming} onClick={submit}>{pending?"收集中…":"确认收集"}</button></div>
  </div>
 </Modal>
}
createRoot(document.getElementById("root")!).render(<SearchDesk/>)
