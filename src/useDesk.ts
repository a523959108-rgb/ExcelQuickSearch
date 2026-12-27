import {nextScreenId} from "./screenId"
import {single,withPendingInput} from "./searchInput"
import {columnMap,filterGroups} from "./selectionColumns"
import {useEffect,useState,useRef,useMemo} from "react"
import {invoke} from "@tauri-apps/api/core"
import {listen} from "@tauri-apps/api/event"
import {engine,defaults,limit,standard,clearChoice,resultColumns,type Kind,type Group,type Hit,type Source,type Stats,type UI,type View,type Page,type Query,type Choice,type Progress,type Patch} from "./data"

function frameLog(failed:boolean,elapsed=0,scope=0){
 void invoke("admin",{op:"ui_event",args:{failed,elapsed:Math.round(elapsed),scope}}).catch(()=>{})
}
type Tab={id:number;view:View;offset:number;choice:Choice;beforeFilters?:Group[];dirty?:boolean;renamed?:boolean;revision?:number;expired?:boolean;hideSource?:boolean}
const blankStats:Stats={files:0,rows:0,roots:[],issues:[],skipped:0,updated:0}
let next=0
const tab=(view=standard):Tab=>({id:++next,view,offset:0,choice:clearChoice(),renamed:view.title!==standard.title&&view.title!==view.query.query})
function currentLookup(view:View,revision?:number):View{
 if(!view.lookup?.selected||view.lookup.selected.revision===revision)return view
 return {...view,lookup:{...view.lookup,selected:undefined},query:{...view.query,linkedCell:undefined,filters:undefined}}
}
export function useEvent<T>(event:string,callback:(data:T)=>void){
 const ref=useRef(callback);ref.current=callback
 useEffect(()=>{
  let live=true
  const started=listen<T>(event,e=>{if(live)ref.current(e.payload)})
  return ()=>{live=false;void started.then(stop=>stop())}
 },[event])
}
export function useDesk(problem:(s:string)=>void,notify:(s:string)=>void){
 useEffect(()=>{
  const failure=()=>frameLog(true)
  window.addEventListener("error",failure);window.addEventListener("unhandledrejection",failure)
  return ()=>{window.removeEventListener("error",failure);window.removeEventListener("unhandledrejection",failure)}
 },[])
 const [pref,setPref]=useState(defaults),[stats,setStats]=useState(blankStats)
 const [catalog,sources]=useState<Source[]>([]),[stamp,time]=useState(0)
 const [catalogRevision,setCatalogRevision]=useState<number>()
 const [snapshots,snap]=useState<Record<Kind,Hit[]>>({pin:[],collection:[]})
 const [progress,report]=useState<Progress>(),[pending,setPending]=useState(false)
 const [tabs,setTabs]=useState(()=>[tab()]),[active,activate]=useState(0),[closed,keep]=useState<Tab>()
 const [error,fail]=useState(""),[page,display]=useState<Page>(),[ms,took]=useState(0),[running,busy]=useState(false)
 const [seq,bump]=useState(0),[loaded,ready]=useState(false),[startup,stop]=useState("")
 const [input,type]=useState(""),[ime,composing]=useState(false)
 const current=tabs.find(t=>t.id===active)??tabs[0],view=current.view,query=view.query
 const revision=page?.revision,dbId=pref.dbId
 const serial=useRef(Promise.resolve()),version=useRef(0)
 const queue=useRef(Promise.resolve())
 const seqSnap=useRef(0)
 const unionBase=query.groupBy==="union"?current.beforeFilters?.find(g=>g.key==="union")?.headers:undefined
 const scope={...query,unionBase,dbId,enhancements:query.entries||view.lookup?[]:pref.enhancements}
 const args={...scope,revision}
 // Bound the first IPC response for very wide tables, including before grouping.
 const pageLimit=useMemo(()=>{
  if(query.entries)return limit
  const selected=new Set(query.sheetScope?.map(s=>s.fileId+":"+s.sheet))
  let width=1
  for(const s of catalog){
   if(selected.size&&!selected.has(s.fileId+":"+s.sheet))continue
   if(query.workspaceId&&s.workspaceId!==query.workspaceId||query.fileId&&s.fileId!==query.fileId||query.sheet&&s.sheet!==query.sheet)continue
   width=Math.max(width,s.headers.length)
  }
  return Math.max(1,Math.min(limit,Math.floor(20000/width)))
 },[query,catalog])
 const waiting=input!==query.query||ime
 function action(job:()=>Promise<unknown>){void job().catch(e=>problem(String(e)))}
 function update(change:Partial<Tab>){
  setTabs(ts=>ts.map(t=>t.id===current.id?{...t,...change}:t))
 }
 function navigate(t:Tab){
  if(t.id===current.id)return
  if(input!==query.query&&!query.entries&&!view.lookup&&!ime)setQuery(input)
  activate(t.id);type(t.view.query.query);composing(false);display(undefined)
  if(t.dirty)setTabs(ts=>ts.map(v=>v.id===t.id?{...v,dirty:false}:v))
 }
 function newView():View{return {...standard,query:{query:"",groupBy:pref.groupBy??query.groupBy}}}
 function create(v=newView()){
  const t=tab(v);setTabs(ts=>[...ts,t]);navigate(t)
 }
 function restore(){if(closed){create(currentLookup(closed.view,catalogRevision));keep(undefined)}}
 function remove(t:Tab){
  keep(t)
  const next=tabs.filter(x=>x!==t)
  if(!next.length)next.push(tab(newView()))
  setTabs(next);if(current===t)navigate(next[Math.max(0,tabs.indexOf(t)-1)])
 }
 const patch:Patch=changes=>{
  setPref(prev=>({...prev,...changes}))
  serial.current=serial.current.then(async()=>{
   await engine("set",{dbId,...changes})
   // Dictionary edits can advance the same index revision as a file sync.
   if(changes.aliases||changes.pinyin||changes.abbr)refreshData(true)
  }).catch(e=>problem("偏好未保存 · "+String(e)))
 }
 // Wait for validation and commit before replacing the toolbar. Keep an
 // invalid draft in the editor without stalling subsequent preference saves.
 function saveConditions(quickConditions:UI["quickConditions"]){
  const save=serial.current.then(async()=>{
   await engine("set",{dbId,quickConditions})
   setPref(prev=>({...prev,quickConditions}))
  })
  serial.current=save.catch(()=>{})
  return save
 }
 function remember(v=view){
  if(pref.noHistory||v.query.entries||!v.query.query.trim())return
  if(JSON.stringify(v.query)!==JSON.stringify(pref.recent[0]?.query))patch({recent:[v,...pref.recent].slice(0,50)})
 }
 function apply(next:Query,clear=false,record=false,lookup=view.lookup,explicitText=false){
  const q=explicitText||lookup||ime?next:withPendingInput(query,next,input)
  if(q!==next)clear=true
  const name=q.entries?"批量 · "+q.entries.length:q.query.trim()||standard.title
  const v={...view,lookup,query:q,title:current.renamed||lookup?view.title:name}
  const beforeFilters=!clear&&q.filters?.length&&q.groupBy===query.groupBy?filterGroups(current.beforeFilters,page?.groups):undefined
  type(q.query);update({view:v,beforeFilters,offset:0,...clear?{choice:clearChoice(),revision:undefined,expired:false}:{}})
  if(record)remember(v)
  if(q===query)bump(n=>n+1)
  display(undefined)
 }
 function setQuery(s:string,immediate=false){apply(single(query,s),true,immediate,view.lookup,true)}
 useEffect(()=>{
  if(!ime&&waiting){
   const timer=setTimeout(()=>setQuery(input),150)
   return ()=>clearTimeout(timer)
  }
 },[input,ime,current.id,waiting])
 useEffect(()=>{
  if(!loaded)return
  const saved=tabs.filter(t=>!t.view.query.entries&&!t.view.lookup)
  const views=saved.map(t=>t.view)
  // Clicked cells and batch inputs are transient. Keep ordinary tabs intact.
  const activeView=current.view.lookup?Math.max(0,saved.length-1):saved.indexOf(current)
  if(JSON.stringify(views)!==JSON.stringify(pref.views)||activeView!==pref.activeView||query.groupBy!==pref.groupBy)
   patch({views,activeView,groupBy:query.groupBy})
 },[tabs,active,loaded])
 async function refreshShots(){
  const id=++seqSnap.current
  const [pin,collection]=await Promise.all((["pin","collection"] as const).map(kind=>engine<Hit[]>("snapshots",{kind})))
  if(seqSnap.current===id)snap({pin,collection})
 }
 function refreshData(afterSync=false){
  action(async()=>{
   const id=++version.current
   const [s,c,ws]=await Promise.all([invoke<Stats>("stats"),engine<Source[]>("catalog"),engine<{revision:number;roots:{lastScanMs:number}[]}>("workspaces")])
   if(id!==version.current)return
   setStats(s);sources(c);setCatalogRevision(ws.revision);time(Math.max(0,...ws.roots.map(w=>w.lastScanMs)))
   if(afterSync)setTabs(ts=>ts.map(t=>{
    const view=currentLookup(t.view,ws.revision)
    if(view!==t.view)return {...t,revision:undefined,expired:false,offset:0,choice:clearChoice(),beforeFilters:undefined,view}
    if(t.revision!==undefined&&t.revision===ws.revision)return t
    const dirty=t.id!==current.id
    // Keep old IDs bound to the original revision until the user explicitly refreshes.
    if(t.choice.ids.length||t.offset)return {...t,dirty,expired:true}
    return {...t,dirty,revision:undefined,view:{...t.view,query:{...t.view.query}}}
   }))
  })
 }
 function refresh(){report(undefined);refreshData(true);action(refreshShots)}
 function resnap(){action(refreshShots);bump(n=>n+1)}
 useEffect(()=>{
  let live=true
  engine<Partial<UI>>("get").then(saved=>{
   if(!live)return
   const p={...defaults,...saved};setPref(p)
   const list=p.views.filter(v=>v?.query&&!v.query.entries&&!v.lookup&&!v.query.linkedCell).map(v=>tab(v))
   if(p.activeView===-1)list.push(tab({...standard,query:{query:"",groupBy:p.groupBy??"schema"}}))
   if(list.length){setTabs(list);navigate(list.at(p.activeView??0)??list[0])}
   else if(p.groupBy)update({view:{...standard,query:{query:"",groupBy:p.groupBy}}})
   refreshData();action(refreshShots);ready(true)
  }).catch(e=>stop(String(e)))
  return ()=>{live=false}
 },[])
 useEffect(()=>{
  const prefer=matchMedia("(prefers-color-scheme:dark)")
  const paint=()=>{document.documentElement.dataset.theme=pref.theme==="system"?(prefer.matches?"dark":"light"):pref.theme}
  paint();prefer.addEventListener("change",paint)
  return ()=>{prefer.removeEventListener("change",paint);delete document.documentElement.dataset.theme}
 },[pref.theme])
 useEvent<Progress>("scan-progress",p=>{
  report(p)
  if(p.done>0&&p.done<p.total&&p.done%10===1&&!stats.rows&&!current.choice.ids.length&&!current.offset){update({revision:undefined});bump(n=>n+1)}
 })
 useEvent<Stats>("index-done",s=>{setStats(s);refresh()})
 useEvent<string>("index-warning",s=>{report(undefined);problem(s)})
 async function scan(add=false){
  setPending(true)
  try{
   const s=await invoke<Stats|null>("scan",{add})
   if(s){setStats(s);refresh();notify("已更新 "+s.updated+" 个文件，跳过 "+s.skipped+" 个未修改文件")}
  }finally{setPending(false);report(undefined)}
 }
 useEffect(()=>{
  if(!loaded||waiting)return
  if(view.lookup&&!query.linkedCell){
   busy(false);display(undefined);fail("")
   return
  }
  if(current.expired){
   busy(false);display(undefined)
   fail("索引已更新，请刷新查询。刷新将返回第一页"+(current.choice.ids.length?"并清除本页签原先勾选的 "+current.choice.ids.length+" 行":"")+"。")
   return
  }
  let live=true
  const start=performance.now()
  busy(true);fail("")
  const screenId=nextScreenId()
  let started=false
  const run=async()=>{
   started=true
   const req={...scope,screenId,offset:current.offset,limit:pageLimit,revision:view.lookup?.selected?.revision??current.revision}
   const mode=query.entries?"batch":"search"
   const fast=!query.entries&&!query.sort&&!current.offset
   let p=await engine<Page>(mode,{...req,quick:fast})
   if(!live)return
   took(p.tookMs);display({...p,screenId})
   requestAnimationFrame(()=>requestAnimationFrame(()=>{
    if(live)frameLog(false,performance.now()-start,query.sheetScope?.length)
   }))
   if(p.revision!==current.revision)update({revision:p.revision})
   if(p.total===null){
    p=await engine<Page>(mode,{...req,revision:p.revision})
    if(!live)return
    display({...p,screenId})
   }
  }
  // Coalesce rapid changes to the sheet tree. Never stack full scans for stale tabs.
  const launch=()=>{queue.current=queue.current.then(()=>live?run():undefined)
   .catch(e=>{if(live){fail(String(e));display(undefined)}}).finally(()=>{if(live)busy(false)})}
  const timer=window.setTimeout(launch,query.sheetScope?.length?65:0)
  return ()=>{
   live=false
   clearTimeout(timer)
   if(started)void engine("cancel_screen",{screenId}).catch(()=>{})
  }
 },[current.id,query,pageLimit,current.offset,current.expired,seq,loaded,pref.enhancements,waiting])
 const projection=useMemo(()=>columnMap(page?.groups,g=>resultColumns(g,pref,query,g)),[page,pref,query])
 const selection=(choice?:Choice,includeFiltered=false)=>{
  const columns=includeFiltered&&choice?.ids.length&&current.beforeFilters
   ?columnMap(page?.groups,g=>resultColumns(g,pref,query,g),current.beforeFilters):projection
  return {columns,...choice}
 }
 function cancel(){
  action(async()=>{await engine("cancel");notify("已请求取消查询")})
 }
 function flip(offset:number){update({offset});display(undefined)}
 function pick(choice:Choice){if(choice.ids.length)remember();update({choice})}
 return {loaded,startup,pref,patch,saveConditions,stats,stamp,progress,pending,scan,action,catalog,catalogRevision,snapshots,resnap,refresh,
  input,type,ime,composing,setQuery,query,view,tabs,current,update,apply,navigate,create,remove,closed,restore,remember,
  pick,page,pageLimit,args,error,running,ms,waiting,flip,cancel,selection}
}
