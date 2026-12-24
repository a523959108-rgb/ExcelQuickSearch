import {useEffect,useMemo,useState,type PointerEvent} from "react"
import {ArrowRight,Columns3,FileSpreadsheet,GripVertical,MousePointerClick,PanelLeft,SquareSplitHorizontal,X} from "lucide-react"
import {Modal} from "./Chrome"
import {SheetTree} from "./SheetTree"
import {Alignment} from "./Alignment"
import {FieldAdvice} from "./FieldAdvice"
import {LookupSource} from "./LookupSource"
import {scopedCatalog} from "./PrimaryDialog"
import {distinct,engine,getValue,num,type Source,type View,type Query,type UI,type SheetRef,type Lookup,type BlockRef,type Patch,type Hit,type Page} from "./data"
import "./LinkedLookup.css"

// Keep explicit checkboxes in sync with Rust query::fold (width and case).
const headerKey=(s:string)=>Array.from(s.trim().replace(/　/g," ").replace(/[！-～]/g,c=>String.fromCharCode(c.charCodeAt(0)-0xfee0)),c=>c.toLowerCase()).join("")
const sheetId=({fileId,sheet}:SheetRef)=>JSON.stringify([fileId,sheet])
const blockId=({fileId,sheet,block}:BlockRef)=>JSON.stringify([fileId,sheet,block])
const blockRef=({fileId,sheet,block}:BlockRef)=>({fileId,sheet,block})
const isOther=(s:SheetRef,main:SheetRef)=>s.fileId!==main.fileId||s.sheet!==main.sheet
function sheets(sources:Source[]){
 const byId=new Map<string,SheetRef>()
 for(const s of sources)byId.set(sheetId(s),{fileId:s.fileId,sheet:s.sheet})
 return [...byId.values()]
}
export function lookupView(query:Query,catalog:Source[],pref:UI):View{
 const scoped=scopedCatalog(catalog,query)
 const candidates=scoped.length?scoped:catalog
 const main=candidates.find(s=>query.primarySource&&!isOther(s,query.primarySource)&&query.primaryFields?.every(f=>s.headers.includes(f)))
  ??candidates.find(s=>pref.lookupSource&&blockId(s)===blockId(pref.lookupSource))??candidates[0]
 const available=sheets(candidates)
 const scope=available.length>1&&available.length<sheets(catalog).length?available.filter(s=>isOther(s,main)):undefined
 return {title:"左右联查",query:{query:"",groupBy:query.groupBy,sheetScope:scope,
  onlineOnly:query.onlineOnly,visibleOnly:query.visibleOnly},compact:false,
  lookup:{source:blockRef(main),preferredFields:query.primaryFields??main.keyColumns??[],filter:"",matchMode:"exact",mappings:{}}}
}
type Props={
 lookup:Lookup;query:Query;catalog:Source[];page?:Page;pref:UI;patch:Patch;revision?:number
 notify:(s:string)=>void;problem:(s:string)=>void
 change:(q:Query,next:Lookup)=>void
}
export function LookupHeading({lookup,query,exit}:{lookup:Lookup;query:Query;exit:()=>void}){
 const cell=query.linkedCell
 return <>
  <div className="line grow linked-heading">
   <strong className="line accent"><SquareSplitHorizontal/>左右联查</strong>
   {cell?<><small className="clip" title={cell.source.sheet}>{cell.source.sheet} · 第 {lookup.selected?.row} 行</small>
    <strong className="clip" title={cell.column}>{cell.column}</strong><ArrowRight/>
    <span className="clip grow" title={cell.value}>{cell.value}</span></>
    :<span className="clip">选择主表，点击左侧单元格查找其他工作表中的相关记录</span>}
  </div>
  <button onClick={exit}><X/>退出联查</button>
 </>
}

export function LookupTools({lookup,query,catalog,page,change,pref,patch,revision}:Props){
 const source=catalog.find(s=>blockId(s)===blockId(lookup.source))
 const [dialog,show]=useState<"targets"|"fields"|"align">()
 const [draft,setDraft]=useState<Query>(query)
 const [filter,search]=useState("")
 const [chosen,pick]=useState<string[]>([])
 const others=useMemo(()=>catalog.filter(s=>isOther(s,lookup.source)),[catalog,lookup.source])
 const targets=useMemo(()=>scopedCatalog(others,query),[others,query])
 const n=useMemo(()=>sheets(targets).length,[targets])
 const cell=query.linkedCell
 const column=cell?.column??""
 const names=useMemo(()=>distinct(targets.flatMap(s=>s.headers)),[targets])
 const request=useMemo(()=>({column,names}),[column,names])
 const [preview,setPreview]=useState<{request:typeof request;matched:string[];failed?:boolean}>()
 useEffect(()=>{
  if(!column)return
  let live=true
  engine<string[]>("linked_targets",request).then(matched=>{
   if(live)setPreview({request,matched})
  }).catch(()=>{if(live)setPreview({request,matched:[],failed:true})})
  return ()=>{live=false}
 },[request,column])
 const ready=preview?.request===request
 const auto=ready?preview.matched:[]
 const manual=!!cell?.targets?.length
 const grouped=useMemo(()=>{
  const groups=new Map<string,string[]>()
  for(const name of names){
   const key=headerKey(name)
   const group=groups.get(key)
   if(group)group.push(name)
   else groups.set(key,[name])
  }
  return groups
 },[names])
 const equivalent=(name:string)=>grouped.get(headerKey(name))??[]
 const actual=manual?distinct(cell!.targets!.flatMap(equivalent)):auto
 const description=!cell?"":actual.length?actual.join("、"):!manual&&!ready?"正在识别目标列…":
  !manual&&preview?.failed?"无法预览对应列，可手动选择":"当前范围未找到对应列，请手动选择"
 const restrict=headerKey(filter)
 const close=()=>show(undefined)
 function apply(next:Lookup,scope:SheetRef[]|undefined|null=query.sheetScope){
  const targets=Object.hasOwn(next.mappings,column)?next.mappings[column]:undefined
  change({...query,sheetScope:scope??undefined,filters:undefined,sort:undefined,
   linkedCell:cell?{...cell,matchMode:next.matchMode,targets}:undefined},next)
  close()
 }
 return <>
  <button title="选择右侧查询的工作表" className={query.sheetScope?"active":""} onClick={()=>{setDraft(query);show("targets")}}>
   <FileSpreadsheet/>目标表 · {num(n)} 张</button>
  <button title={description||"点击左侧单元格后可指定对应的目标列"} disabled={!cell}
   onClick={()=>{pick(actual);search("");show("fields")}}><Columns3/>
   <span className="clip">{!actual.length?"选择目标列":(manual?"指定":"自动匹配")+" · "+actual.length+" 列"}</span></button>
  <select aria-label="联查匹配方式" value={lookup.matchMode} onChange={e=>apply({...lookup,matchMode:e.target.value as Lookup["matchMode"]})}>
   <option value="exact">整格匹配</option><option value="contains">包含匹配</option>
  </select>
  <small className="clip grow linked-preview" title={description}>{description}</small>
  <button disabled={!source||!targets.length||revision===undefined} title="按主表筛选范围逐行对齐目标表" onClick={()=>show("align")}><SquareSplitHorizontal/>批量比对</button>
  {dialog==="align"&&source&&targets.length>0&&revision!==undefined&&<Alignment key={revision} {...{source,targets,lookup,query,pref,patch,revision,close}}/>}
  {dialog==="targets"&&<Modal title="选择联查目标表" close={close}>
   <p>已排除主表「{lookup.source.sheet}」。未勾选时查询其他全部工作表。</p>
   <div className="linked-tree"><SheetTree catalog={others} page={draft.sheetScope===query.sheetScope?page:undefined} query={draft} apply={setDraft} close={close}/></div>
   <div className="buttons"><button onClick={()=>setDraft({...draft,sheetScope:undefined})}>全部其他表</button>
    <div className="grow"/><button onClick={close}>取消</button>
    <button className="primary" onClick={()=>apply(lookup,draft.sheetScope??null)}>应用范围</button></div>
  </Modal>}
  {dialog==="fields"&&<Modal title={"选择「"+column+"」对应的目标列"} close={close}>
   <p>自动匹配同名列和同一对象的编码、名称对应列。手动指定后只查勾选的列，本次联查会按主表字段记住选择。</p>
   {grouped.size!==names.length&&<p>仅大小写、全半角不同的列名会一起勾选。</p>}
   <div className="line">
    <input className="txt grow" autoFocus aria-label="查找目标列" placeholder="查找目标列" value={filter} onChange={e=>search(e.target.value)}/>
    <FieldAdvice column={column} names={names} onPick={n=>pick(distinct([...chosen,...equivalent(n)]))}/>
   </div>
   <div className="linked-fields">{distinct([...auto,...names]).filter(name=>headerKey(name).includes(restrict)).map(name=>
    <label key={name} title={name}><input type="checkbox" checked={chosen.includes(name)} onChange={e=>pick(e.target.checked?[...chosen,...equivalent(name)]:chosen.filter(x=>headerKey(x)!==headerKey(name)))}/>
     <span className="clip">{name}</span>{name===column?<small>同名列</small>:auto.includes(name)&&<small>自动匹配</small>}</label>)}</div>
   <div className="buttons"><button onClick={()=>{
     const mappings={...lookup.mappings}
     delete mappings[column]
     apply({...lookup,mappings})
    }}>恢复自动</button>
    {!!equivalent(column).length&&<button onClick={()=>pick(equivalent(column))}>仅同名列</button>}
    <button onClick={()=>pick(names)}>全部列</button><button onClick={()=>pick([])}>清空</button>
    <div className="grow"/><button onClick={close}>取消</button>
    <button disabled={!chosen.length} className="primary" onClick={()=>{
     apply({...lookup,mappings:{...lookup.mappings,[column]:chosen}})
    }}>应用 {chosen.length} 列</button></div>
  </Modal>}
 </>
}

export function LookupPane({lookup,query,catalog,pref,patch,revision,change,notify,problem}:Props){
 const [ratio,resize]=useState(pref.lookupWidth??38)
 const options=useMemo(()=>{
  const titles=new Map<string,number>()
  const rows=catalog.map(s=>{
   const label=s.file+" / "+s.sheet+" · "+s.block
   titles.set(label,(titles.get(label)??0)+1)
   return {id:blockId(s),src:s,label}
  })
  return rows.map(s=>({...s,label:s.label+(titles.get(s.label)!>1?" · "+s.src.path:"")}))
 },[catalog])
 const selected=blockId(lookup.source)
 const current=options.find(s=>s.id===selected)?.src
 function switchSource(s:Source){
  const source=blockRef(s)
  const {fileId,sheet}=lookup.source
  const scope=query.sheetScope?.map(target=>isOther(target,s)?target:{fileId,sheet})
  change({...query,linkedCell:undefined,sheetScope:scope?.length?scope:undefined,sort:undefined,filters:undefined},
   {source,filter:"",preferredFields:s.keyColumns??[],matchMode:lookup.matchMode,mappings:{}})
  patch({lookupSource:source})
 }
 function choose(hit:Hit,column:string){
  if(revision===undefined)return
  const value=getValue(hit,column)
  if(!value.trim())return
  const targets=Object.hasOwn(lookup.mappings,column)?lookup.mappings[column]:undefined
  change({...query,filters:undefined,sort:undefined,linkedCell:{source:{fileId:hit.fileId,sheet:hit.sheet},column,value,matchMode:lookup.matchMode,targets}},
   {...lookup,selected:{id:hit.id,row:hit.row,column,revision}})
 }
 function drag(e:PointerEvent<HTMLDivElement>){
  if(e.buttons!==1)return
  const rect=e.currentTarget.parentElement!.getBoundingClientRect()
  resize(Math.round(Math.max(30,Math.min(60,100*(e.clientX-rect.left)/rect.width))))
 }
 return <>
  <aside className="linked-left" style={{width:ratio+"%"}}>
   <div className="line linked-select">
    <PanelLeft className="accent"/>
    <select className="grow" title={current?.path} aria-label="联查主表" value={selected}
     onChange={e=>{const s=options.find(o=>o.id===e.target.value);if(s)switchSource(s.src)}}>
     {!current&&<option disabled value={selected}>原主表不可用，请重新选择</option>}
     {options.map(({id,label})=><option key={id} value={id}>{label}</option>)}
    </select>
   </div>
   {current&&revision!==undefined?<LookupSource {...{notify,problem}} pref={pref} patch={patch} key={selected} dbId={pref.dbId} source={current} revision={revision} selected={lookup.selected} choose={choose}
    onlineOnly={query.onlineOnly} visibleOnly={query.visibleOnly}
    filter={lookup.filter} sourceFilters={lookup.sourceFilters}
    changeFilter={(filter,sourceFilters)=>change({...query,linkedCell:undefined,filters:undefined,sort:undefined},{...lookup,filter,sourceFilters,selected:undefined})}
    preferredFields={lookup.preferredFields}/>:<div className="center"><MousePointerClick/><p>请重新选择主表</p></div>}
  </aside>
  <div role="separator" aria-orientation="vertical" aria-label="调整左右分屏" aria-valuenow={ratio} aria-valuemin={30} aria-valuemax={60}
   tabIndex={0} className="linked-divider" onPointerDown={e=>e.currentTarget.setPointerCapture(e.pointerId)}
   onPointerMove={e=>{if(e.currentTarget.hasPointerCapture(e.pointerId))drag(e)}} onPointerUp={()=>patch({lookupWidth:ratio})}
   onDoubleClick={()=>{resize(38);patch({lookupWidth:38})}}
   onKeyDown={e=>{if(e.key==="ArrowLeft"||e.key==="ArrowRight"){
    const n=Math.max(30,Math.min(60,ratio+(e.key==="ArrowLeft"?-2:2)));resize(n);patch({lookupWidth:n})
   }}}><GripVertical/></div>
 </>
}
