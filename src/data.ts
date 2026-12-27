import {invoke} from "@tauri-apps/api/core"
import type {SnapshotCandidateRequest} from "../contracts/ipc"
export const engine=<T=unknown>(op:string,args:object={})=>invoke<T>("engine_cmd",{op,args})
export type Root={id:number,path:string,enabled?:boolean,splitSource?:boolean,lastScanMs?:number}
// Older pin/collection snapshots have a source path but no live catalog metadata.
export const isSplitSource=(s:{path:string;splitSource?:boolean;meta?:{splitSource?:boolean}})=>s.splitSource??s.meta?.splitSource??/\.duckdb$/i.test(s.path)
export const splitOrdinal="拆分库快照内的明细序号，刷新后可能变化，不对应 Excel 原表行号。"
export const rowLabel=(s:Source)=>isSplitSource(s)?"序号":"行号"
export const sheetLabel=(s:Pick<Source,"sheet"|"block"|"path"|"splitSource">)=>isSplitSource(s)?s.sheet:s.sheet+" · "+s.block
export const splitStamp=(ms?:number)=>ms?new Date(ms).toLocaleString("zh-CN",{hour12:false}):"暂无记录"
export interface Stats { roots:Root[];files:number;rows:number;issues:string[];skipped:number;updated:number;lastSync?:number }
export interface Progress {done:number;total:number;file:string}
export type Kind="pin"|"collection"
export type Area=Kind|"result"
export type SheetRef={fileId:number;sheet:string}
export type BlockRef=SheetRef & {block:string}
export type KeyMode="auto"|"whole"|"name"|"code"
export type TargetRef=BlockRef&{index:number;name:string}
export type LinkedCell={targetRefs?:TargetRef[];keyMode?:KeyMode;source:BlockRef;blocks?:BlockRef[];column:string;value:string;matchMode:"exact"|"contains";targets?:string[]}
export type SourceFilter={column:string;values:{key:string;label:string}[]}
export type Lookup={
 source:BlockRef;blocks?:BlockRef[];filter:string;sourceFilters?:SourceFilter[];preferredFields:string[];matchMode:LinkedCell["matchMode"]
 targetRefs?:Record<string,TargetRef[]>;keyModes?:Record<string,KeyMode>
 mappings:Record<string,string[]>;selected?:{id:number;row:number;column:string;revision:number}
}
export interface Source extends SheetRef {splitSource?:boolean;lastScanMs?:number;workspaceId:number;file:string;block:string;headers:string[];path:string;keyColumns:string[];rows?:number}
export interface Hit extends Source {
  id:number;row:number;firstCol:number;values:string[];pinned:boolean;pinId?:number|null;stale:boolean
  group:string;schema:string;types:string[];meta:any;matchedKeywords:string[];reasons:string[];matchedColumns:string[];inputRow?:number
  note:string;groupName:string;projection:string[];state:string;capturedMs:number;memoryOnly?:boolean
}
export type Alias={name:string;columns:string[];workspaceId?:number;fileId?:number;sheet?:string;block?:string}
export type Group={key:string;headers:string[];empty:string[];count:number;title:string}
export type Scope={workspaceId?:number;fileId?:number;sheet?:string;sheetScope?:SheetRef[];block?:string;onlineOnly?:boolean;history?:boolean;visibleOnly?:boolean;searchFormulas?:boolean}
export type Rule={column:string;value:string;values?:string[];missing?:boolean;exact?:boolean;group?:string}
export type Sort={column:string;desc:boolean;type:"auto"|"text"|"date"|"number"}
export type BatchMode="lookup"|"reconcile"
export type Batch={mode:BatchMode;withinQuery?:string;entries:string[];columnFilter?:string;columnExact?:boolean;returnColumns?:string[];matchMode:"contains"|"exact";part?:"main"|"detail"}
export type GroupBy="sheet"|"schema"|"union"
export type Query=Scope&Partial<Batch>&{query:string;filters?:Rule[];filtersLocked?:boolean;expandPrimary?:boolean;sort?:Sort;groupBy:GroupBy;dedup?:"row";primaryFields?:string[];primarySource?:SheetRef;linkedCell?:LinkedCell;enhancements?:string[];revision?:number;dbId?:string}
export type LookupRow={inputRow:number;raw:string;status:"blank"|"none"|"one"|"many";duplicate:boolean;count:number;output:string[];matched:string;note:string}
export type Page={cache?:'hit'|'stored'|'large'|'offline'|'busy';screenId?:number;items:Hit[];total:number|null;hasMore:boolean;dbId:string;revision:number;queryId:string;groups:Group[];sheetCounts?:(SheetRef&{count:number})[];duplicates?:number;supplementCount?:number;suggestions:Hit[];suggestionCount:number;tookMs:number;matchedKeywords?:string[];unmatchedKeywords?:string[];inputRows?:number;uniqueCount?:number;main?:LookupRow[];mainHeaders?:string[];detailCount?:number;memoryOnly?:boolean;warnings?:string[]}
export type Choice={ids:number[];cells:Record<number,string[]>}
export const clearChoice=():Choice=>({ids:[],cells:{}})
export type Totals={rows:number;sources:number;nonEmpty:number;numericCount:number;byUnit:{unit:string;count:number;sum:number;average:number}[];warning?:string}
export type Compare={id:number;status:"unchanged"|"modified"|"reordered"|"moved"|"missing"|"ambiguous"|"unverified";reason:string;moved:boolean;changedColumns:string[];candidates:Hit[]}
export function loadSnapshotCandidates({id,dbId,query,revision,limit,offset}:SnapshotCandidateRequest){
 return engine<Page>("snapshot_candidates",{id,dbId,query,revision,limit,offset})
}
export function findPinnedSnapshot(pins:Hit[],hit:Hit){
 // A split source keeps its file ID when the picker switches authorized paths.
 return pins.find(p=>p.id===hit.pinId&&p.sheet===hit.sheet&&p.block===hit.block&&p.row===hit.row&&p.firstCol===hit.firstCol&&p.schema===hit.schema&&
  (isSplitSource(hit)?isSplitSource(p)&&p.fileId>0&&p.fileId===hit.fileId:p.path===hit.path))
}
export type View={title:string;query:Query;compact:boolean;lookup?:Lookup}
export type Saved=View&{category?:string}
export type ColumnConfig={order?:string[];width?:Record<string,number>}
export type Layout="top"|"right"|"full"|"fold"
export type Mode="excel"|"card"|"markdown"|"plain"|"custom"
export type CopySpec={name:string;pattern:string;separator:string}
export type QuickCondition={name:string;query:string}
export type LookupPreset={
 name:string;lookup:Lookup;parts:{ref:BlockRef;path:string;headers:string[];order?:string[]}[]
 onlineOnly?:boolean;visibleOnly?:boolean;hideEmpty?:boolean
 master?:{hidden:string[];frozen:string[]}
}
export type UI={
 lookupPresets?:LookupPreset[]
 alignmentMode?:"plain"|"cpu"|"gpu"
 quickConditions?:QuickCondition[]|null
 groupBy?:GroupBy;treeHidden?:boolean;activeView?:number
 lookupSource?:BlockRef;lookupWidth?:number;lookupHideEmpty?:boolean
 masterColumns?:Record<string,{hidden:string[];frozen:string[]}>
 dbId:string;revision:number;mode:BatchMode;theme:"light"|"dark"|"system";layout:Layout;pinWidth:number;pinHeight:number
 views:View[];recent:View[];noHistory:boolean;favorites:Saved[];columns:Record<string,ColumnConfig>;aliases:Alias[];pinyin:Record<string,string>;abbr:Record<string,string[]>
 lists:string[];batches:{name:string;entries:string[]}[];templates:CopySpec[];enhancements:string[]
}
export const defaults:UI={dbId:"",revision:0,mode:"lookup",theme:"system",layout:"top",pinWidth:38,pinHeight:220,views:[],recent:[],noHistory:false,favorites:[],columns:{},aliases:[],pinyin:{},abbr:{},lists:["默认清单"],batches:[],templates:[],enhancements:[]}
export type Patch=(changes:Partial<UI>)=>void
export const standard={title:"新查询",query:{query:"",groupBy:"schema"},compact:false} as View
export const limit=200
export const num=(n:number)=>n.toLocaleString("zh-CN")
export const words=(s:string)=>s.split(/[,，;；\n]/).map(x=>x.trim()).filter(Boolean)
export const distinct=<T,>(a:T[])=>[...new Set(a)]
export function address(row:Hit){
 if(isSplitSource(row))return "序号 "+row.row
 let letters=""
 for(let c=row.firstCol;c>0;c=Math.floor((c-1)/26)) letters=String.fromCharCode(65+((c-1)%26))+letters
 return letters+row.row
}
export const basename=(s:string)=>s.split(/[\\/]/).filter(Boolean).pop()||s
export const schema=(r:Pick<Hit,"headers">)=>JSON.stringify(r.headers)
export function visible(r:Pick<Hit,"headers">,columns:UI["columns"]){
 const saved=columns[schema(r)]?.order
 if(!saved?.length)return r.headers
 const names=new Set(r.headers)
 const order=saved.filter(c=>names.has(c))
 return order.length?order:r.headers
}
export function resultColumns(first:Pick<Hit,"headers">,pref:UI,query?:Query,group?:Group){
 const names=visible(first,pref.columns)
 if(!query?.linkedCell||!pref.lookupHideEmpty||!group?.empty?.length)return names
 const empty=new Set(group.empty)
 return names.filter(c=>!empty.has(c))
}
export function groups(items:Hit[]){
 const map=new Map<string,Hit[]>()
 for(const x of items){
  const k=x.group||schema(x)
  if(!map.has(k))map.set(k,[])
  map.get(k)!.push(x)
 }
 return [...map]
}
export const getValue=(h:Hit,c:string)=>h.values[h.headers.indexOf(c)]??""
// Share each group's ordered columns while keeping unselected intersections empty.
export function subset(h:Hit,cols:string[],selected=cols):Hit{
 const wanted=new Set(selected),positions=new Map<string,number>()
 h.headers.forEach((name,index)=>{if(wanted.has(name)&&!positions.has(name))positions.set(name,index)})
 const indices=cols.map(c=>positions.get(c)??-1)
 const types=indices.map(i=>i<0?"empty":h.types?.[i]??"text")
 const meta={...h.meta,types,raw:indices.map(i=>h.meta?.raw?.[i]??null)}
 for(const key of ["formulas","units"])meta[key]=indices.map(i=>h.meta?.[key]?.[i]??"")
 for(const key of ["inherited","hiddenCols"])meta[key]=indices.flatMap((i,j)=>h.meta?.[key]?.includes(i)?[j]:[])
 return {...h,meta,headers:cols,values:indices.map(i=>h.values[i]??""),types}
}
// A saved snapshot can contain more data than was collected. Only an
// explicit cell selection overrides its saved fields, never a row action.
export function snapshotColumns(hit:Pick<Hit,"projection">,current:string[],cells?:string[]){
 const names=new Set(cells??(hit.projection?.length?hit.projection:current))
 return current.filter(c=>names.has(c))
}
export type ColumnRestore={label:string;columns:Columns}
export type DeliveryWarning={message:string;blocked:boolean;restore?:ColumnRestore}
export type SnapshotDelivery={rows:Hit[];count:number;warning?:DeliveryWarning}
export function snapshotDelivery(hits:Hit[],choice:Choice,columns:Columns,all=false,kind:Kind="collection"):SnapshotDelivery{
 const ids=all?undefined:new Set(choice.ids),unions=new Map<string,Set<string>>()
 const hidden=new Set<string>(),missing=new Set<string>()
 const restore=new Map<string,Set<string>>()
 let empty=0,explicit=false
 const rows=hits.filter(h=>!ids||ids.has(h.id)).map(h=>{
  const current=visible(h,columns),key=schema(h)
  const cells=all?undefined:choice.cells[h.id]
  const fields=snapshotColumns(h,current,cells)
  // Validate each row before the union fills other rows' columns with blanks.
  if(!fields.length)empty++
  const requested=cells??h.projection
  if(requested?.length>fields.length){
   const shown=new Set(current),available=new Set(h.headers)
   for(const name of requested){
    if(shown.has(name))continue
    if(!available.has(name)){missing.add(name);continue}
    if(cells&&h.projection?.length&&!h.projection.includes(name))explicit=true
    hidden.add(name)
    if(!restore.has(key))restore.set(key,new Set(current))
    restore.get(key)!.add(name)
   }
  }
  if(!unions.has(key))unions.set(key,new Set())
  for(const c of fields)unions.get(key)!.add(c)
  return {h,fields,key,current}
 })
 let warning:DeliveryWarning|undefined
 if(empty||hidden.size||missing.size){
  const blocked=!!(empty||missing.size)
  let message=empty?num(empty)+" 行没有可交付的显示列。":""
  if(missing.size)message+="快照缺少「"+[...missing].join("、")+"」，请核对最新索引值并重新关联。"
  if(hidden.size)message+="「"+[...hidden].join("、")+"」已隐藏。"+(blocked?"请恢复这些列或重新选择字段。":"本次只包含可见字段。")
  warning={message,blocked}
  if(restore.size){
   const next={...columns}
   for(const [key,names] of restore)next[key]={...columns[key],order:[...names]}
   warning.restore={label:explicit?"恢复选中列":kind==="pin"?"恢复已固定列":"恢复已收集列",columns:next}
  }
 }
 const order=new Map<string,string[]>()
 const projected=warning?.blocked?[]:rows.map(({h,fields,key,current})=>{
  if(!order.has(key))order.set(key,current.filter(c=>unions.get(key)!.has(c)))
  return subset(h,order.get(key)!,fields)
 })
 return {count:rows.length,rows:projected,warning}
}
export function localProjection(hits:Hit[],choice:Choice,columns:Columns,all=false){
 return snapshotDelivery(hits,choice,columns,all).rows
}

export function snapshotSources(kind:Kind,label:string,hits:Hit[],filtered:Hit[],choice:Choice,columns:Columns){
 const sources:ExportSource[]=[]
 function push(id:string,title:string,scope:SnapshotDelivery,filteredOut?:number){
  const warning=scope.count?scope.warning:{blocked:true,message:filteredOut?
   "没有已选行通过筛选。请放宽筛选或明确选择「已选全部」。":"当前筛选下没有记录，请放宽条件或选择其他范围。"}
  sources.push({id,label:label+" · "+title+" "+num(scope.count)+" 行",rows:scope.rows,filteredOut,warning})
 }
 if(choice.ids.length){
  const selected=snapshotDelivery(hits,choice,columns,false,kind)
  const kept=filtered.length===hits.length?selected:snapshotDelivery(filtered,choice,columns,false,kind)
  const excluded=selected.count-kept.count
  // Keep the safe default even if every selected row has been filtered out.
  if(excluded>0)push(kind+"-selected-visible","已选且通过筛选",kept,excluded)
  push(kind+"-selected","已选全部",selected,excluded)
 }
 if(filtered.length||!choice.ids.length)push(kind,"当前筛选全部",snapshotDelivery(filtered,choice,columns,true,kind))
 return sources
}
export function project(items:Hit[],source=false,extra=false){
 const names=new Set(items.flatMap(h=>h.headers))
 const labels=[...names]
 const keywords=items.some(h=>h.matchedKeywords?.length)
 for(let title of [...(source?["来源文件","工作表","表块","原始坐标"]:[]),...(extra&&keywords?["命中关键词"]:[])]){
  while(names.has(title))title+="_来源"
  names.add(title)
 }
 const rows=items.map(h=>[...labels.map(c=>getValue(h,c)),...(source?[h.file,h.sheet,isSplitSource(h)?"":h.block,address(h)]:[]),...(extra&&keywords?[h.matchedKeywords.join("、")]:[])])
 return {headers:[...names],rows}
}
export type TableData={headers:string[];rows:string[][]}
export function copyTable(table:TableData,mode:string="excel",includeHeader=true){
 if(!table.headers.length||!table.rows.length)return Promise.reject(Error("请先选择可见字段和数据行"))
 return invoke<void>("copy_rows",{...table,mode,includeHeader:includeHeader||mode==="card"||mode==="markdown"})
}
export const copyText=(value:string)=>copyTable({headers:["文本"],rows:[[value]]},"plain",false)
export function summary(items:Hit[]):Totals{
 const units=new Map<string,number[]>()
 let numericCount=0,nonEmpty=0
 const sources=new Set<string>()
 for(const h of items){
  sources.add(JSON.stringify([h.path,h.sheet,h.block]))
  h.values.forEach((v,i)=>{
   if(!v)return
   nonEmpty++
   if(!["number","float","int","numeric"].includes(h.types?.[i]))return
   const n=Number(v.replaceAll(",",""))
   if(!Number.isFinite(n))return
   const unit=unitName(h,i)
   numericCount++
   if(!units.has(unit))units.set(unit,[])
   units.get(unit)!.push(n)
  })
 }
 return {rows:items.length,sources:sources.size,nonEmpty,numericCount,byUnit:[...units].map(([unit,arr])=>{
  const sum=arr.reduce((a,b)=>a+b,0)
  return {unit,count:arr.length,sum,average:sum/arr.length}
 })}
}
export const unitName=(h:Hit,i:number)=>h.meta?.units?.[i]||h.headers[i]?.match(/[（(]([^()（）]+)[）)]/)?.[1]||""
export type Columns=UI["columns"]
export type ExportSource={filteredOut?:number|(()=>Promise<number>);warning?:DeliveryWarning;id:string;label:string;rows:Hit[];args?:Record<string,unknown>}
