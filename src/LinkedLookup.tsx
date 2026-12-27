import {Alignment} from "./DeferredDialogs"
import {useEffect,useMemo,useRef,useState,type PointerEvent} from "react"
import {ArrowRight,Columns3,FileSpreadsheet,GripVertical,MousePointerClick,PanelLeft,SquareSplitHorizontal,X} from "lucide-react"
import {Modal} from "./Chrome"
import {backup,backupName,blockId,blockRef,label,sheetId,sheets,targetCatalog,PresetDialog,TargetDialog} from "./LookupScopes"
import {FieldAdvice} from "./FieldAdvice"
import {LookupSource} from "./LookupSource"
import {scopedCatalog} from "./PrimaryDialog"
import {isSplitSource,distinct,engine,getValue,num,type Source,type View,type Query,type UI,type Lookup,type BlockRef,type Patch,type Hit,type Page} from "./data"
import "./LinkedLookup.css"
import {bindFields,fieldId,keyModes,linkedRules,optionsFor} from "./linkedFields"
import type {KeyMode} from "./data"

function ModeSelect({mode,set}:{mode:KeyMode;set:(mode:KeyMode)=>void}){
 return <label>混合列取值<select aria-label="联查混合列取值" value={mode} onChange={e=>set(e.target.value as KeyMode)}>
  {Object.entries(keyModes).map(([id,text])=><option key={id} value={id}>{text}</option>)}
 </select></label>
}
function TargetOption({item,checked,select,hint}:{item:ReturnType<typeof optionsFor>[number];checked:boolean;select:(v:boolean)=>void;hint?:string}){
 const {field,source}=item
 return <label title={source.path+" / "+source.sheet+" · "+source.block+" · 第 "+(field.index+1)+" 列"}>
  <input type="checkbox" checked={checked} onChange={e=>select(e.target.checked)}/>
  <strong className="clip">{field.name}</strong><small className="grow clip">{label(source)} · 第 {field.index+1} 列</small><small>{hint}</small>
 </label>
}

// Width folding helps find candidates but never identifies a chosen field.
const headerKey=(s:string)=>Array.from(s.trim().replace(/　/g," ").replace(/[！-～]/g,c=>String.fromCharCode(c.charCodeAt(0)-0xfee0)),c=>c.toLowerCase()).join("")
type Preview={key:string;rule:string;targets:{name:string;rule:string}[]}
export function lookupView(query:Query,catalog:Source[],pref:UI):View{
 const scoped=scopedCatalog(catalog,query)
 const candidates=scoped.length?scoped:catalog
 const main=candidates.find(s=>query.primarySource&&sheetId(s)===sheetId(query.primarySource)&&query.primaryFields?.every(f=>s.headers.includes(f)))
  ??candidates.find(s=>pref.lookupSource&&blockId(s)===blockId(pref.lookupSource))??candidates[0]
 const scopedTargets=candidates.length>1&&(query.sheetScope?.length||query.workspaceId||query.fileId||query.sheet||query.block)
 const blocks=scopedTargets?candidates.filter(s=>blockId(s)!==blockId(main)).map(blockRef):undefined
 const scope=blocks?sheets(blocks):undefined
 return {title:"左右联查",query:{query:"",groupBy:query.groupBy,sheetScope:scope,
  onlineOnly:query.onlineOnly,visibleOnly:query.visibleOnly},compact:false,
  lookup:{source:blockRef(main),blocks,preferredFields:query.primaryFields??main.keyColumns??[],filter:"",matchMode:"exact",mappings:{}}}
}
type Props={
 lookup:Lookup;query:Query;catalog:Source[];page?:Page;pref:UI;patch:Patch;revision?:number
 notify:(s:string)=>void;problem:(s:string)=>void
 change:(q:Query,next:Lookup)=>void
}
export function LookupHeading({lookup,query,catalog,exit}:{catalog:Source[];lookup:Lookup;query:Query;exit:()=>void}){
 const cell=query.linkedCell
 const source=cell&&catalog.find(s=>blockId(s)===blockId(cell.source))
 return <>
  <div className="line grow linked-heading">
   <strong className="line accent"><SquareSplitHorizontal/>左右联查</strong>
   {cell?<><small className="clip" title={cell.source.sheet}>{cell.source.sheet} · {source&&isSplitSource(source)?"序号 "+lookup.selected?.row:"第 "+lookup.selected?.row+" 行"}</small>
    <strong className="clip" title={cell.column}>{cell.column}</strong><ArrowRight/>
    <span className="clip grow" title={cell.value}>{cell.value}</span></>
    :<span className="clip">选择主表，点击左侧单元格查找其他工作表中的相关记录</span>}
  </div>
  <button onClick={exit}><X/>退出联查</button>
 </>
}

export function LookupTools({lookup,query,catalog,page,change,pref,patch,revision,notify}:Props){
 const source=catalog.find(s=>blockId(s)===blockId(lookup.source))
 const [dialog,show]=useState<"targets"|"fields"|"align"|"preset">()
 const [filter,search]=useState("")
 const [chosen,pick]=useState<string[]>([])
 const [mode,setMode]=useState<KeyMode>("auto")
 const others=useMemo(()=>catalog.filter(s=>blockId(s)!==blockId(lookup.source)),[catalog,lookup.source])
 const targets=useMemo(()=>targetCatalog(others,lookup,query),[others,lookup,query])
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
 const manual=!!cell&&(!!cell.targets?.length||!!cell.targetRefs)
 const fields=useMemo(()=>optionsFor(targets),[targets])
 const selectedIds=cell?.targetRefs&&new Set(cell.targetRefs.map(fieldId))
 const choices=fields.filter(f=>selectedIds?selectedIds.has(f.id):(manual?cell?.targets??[]:auto).includes(f.field.name))
 const actual=choices.map(f=>f.field.name)
 const chosenSet=new Set(chosen)
 const kept=fields.filter(f=>chosenSet.has(f.id)).map(f=>f.field)
 const actualNames=distinct(actual)
 const description=!cell?"":actual.length?actualNames.join("、"):!manual&&!ready?"正在识别目标列…":
  !manual&&preview?.failed?"无法预览对应列，可手动选择":"当前范围未找到对应列，请手动选择"
 const restrict=headerKey(filter)
 const close=()=>show(undefined)
 function apply(next:Lookup){
  const rules=linkedRules(next,column)
  change({...query,sheetScope:next.blocks?sheets(next.blocks):undefined,filters:undefined,sort:undefined,
   linkedCell:cell?{...cell,blocks:next.blocks,matchMode:next.matchMode,...rules}:undefined},next)
  close()
 }
 return <>
  <button title="选择右侧查询的工作表" className={query.sheetScope?"active":""} onClick={()=>show("targets")}>
   <FileSpreadsheet/>目标表 · {num(n)} 张</button>
  <button title="保存或复用主表、目标表块、筛选与显示列" onClick={()=>show("preset")}>联查方案</button>
  <button title={description||"点击左侧单元格后可指定对应的目标列"} disabled={!cell}
   onClick={()=>{pick(choices.map(f=>f.id));setMode(cell?.keyMode??"auto");search("");show("fields")}}><Columns3/>
   <span className="clip">{!actual.length?"选择目标列":(manual?"指定":"自动匹配")+" · "+actual.length+" 列"}</span></button>
  <select aria-label="联查匹配方式" value={lookup.matchMode} onChange={e=>apply({...lookup,matchMode:e.target.value as Lookup["matchMode"]})}>
   <option value="exact">整格匹配</option><option value="contains">包含匹配</option>
  </select>
  <small className="clip grow linked-preview" title={description}>{description}</small>
  <button disabled={!source||!targets.length||revision===undefined} title="按主表筛选范围逐行对齐目标表" onClick={()=>show("align")}><SquareSplitHorizontal/>批量比对</button>
  {dialog==="align"&&source&&targets.length>0&&revision!==undefined&&<Alignment key={revision} {...{source,targets,lookup,query,pref,patch,revision,close}}/>}
  {dialog==="targets"&&<TargetDialog {...{others,query,lookup,source,page,close}} apply={blocks=>apply({...lookup,blocks})}/>}
  {dialog==="preset"&&<PresetDialog {...{source,lookup,targets,query,catalog,pref,patch,change,notify,close}}/>}
  {dialog==="fields"&&<Modal title={"选择「"+column+"」对应的目标列"} close={close}>
   <p>自动匹配同名列和同一对象的编码、名称对应列。手动指定后只查勾选的列，本次联查会按主表字段记住选择。</p>
   <div className="line"><ModeSelect mode={mode} set={setMode}/><small>按文件、工作表和列位置分别勾选。名称与编码合在一列时可指定取值。</small></div>
   <div className="line">
    <input className="txt grow" autoFocus aria-label="查找目标列" placeholder="查找目标列" value={filter} onChange={e=>search(e.target.value)}/>
    <FieldAdvice column={column} cell={cell} names={names} onPick={n=>{
     const found=fields.filter(f=>f.field.name===n)
     if(found.length===1)pick(distinct([...chosen,found[0].id]))
     else{search(n);notify("多个表都有这列，请按来源勾选")}
    }}/>
   </div>
   <div className="linked-fields">{fields.filter(({field,source})=>headerKey(field.name+" "+label(source)).includes(restrict))
    .sort((a,b)=>Number(auto.includes(b.field.name))-Number(auto.includes(a.field.name)))
    .map(f=><TargetOption key={f.id} item={f} checked={chosenSet.has(f.id)} select={v=>pick(v?[...chosen,f.id]:chosen.filter(x=>x!==f.id))} hint={f.field.name===column?"同名列":auto.includes(f.field.name)?"自动匹配":""}/>)}</div>
   <div className="buttons"><button onClick={()=>apply(bindFields(lookup,column,[],"auto"))}>恢复自动</button>
    {names.includes(column)&&<button onClick={()=>pick(fields.filter(f=>f.field.name===column).map(f=>f.id))}>仅同名列</button>}
    <button onClick={()=>pick(fields.map(f=>f.id))}>全部列</button><button onClick={()=>pick([])}>清空</button>
    <div className="grow"/><button onClick={close}>取消</button>
    <button disabled={!kept.length} className="primary" onClick={()=>apply(bindFields(lookup,column,kept,mode))}>应用 {kept.length} 列</button></div>
  </Modal>}
 </>
}

export function LookupPane({lookup,query,catalog,pref,patch,revision,change,notify,problem}:Props){
 const [ratio,resize]=useState(pref.lookupWidth??38)
 const options=useMemo(()=>{
  const titles=new Map<string,number>()
  const rows=catalog.map(s=>{
   const title=label(s)
   titles.set(title,(titles.get(title)??0)+1)
   return {id:blockId(s),src:s,label:title}
  })
  return rows.map(s=>({...s,label:s.label+(titles.get(s.label)!>1?" · "+s.src.path:"")}))
 },[catalog])
 const selected=blockId(lookup.source)
 const current=options.find(s=>s.id===selected)?.src
 function switchSource(s:Source){
  const source=blockRef(s)
  const blocks=lookup.blocks?.map(target=>blockId(target)===blockId(s)?lookup.source:target)
  const scope=blocks?sheets(blocks):undefined
  change({...query,linkedCell:undefined,sheetScope:scope?.length?scope:undefined,sort:undefined,filters:undefined},
   {source,blocks,filter:"",preferredFields:s.keyColumns??[],matchMode:lookup.matchMode,mappings:{}})
  patch({lookupSource:source})
 }
 const available=useMemo(()=>targetCatalog(catalog,lookup,query),[catalog,lookup,query])
 const backups=available.filter(backup)
 const names=useMemo(()=>distinct(available.flatMap(s=>s.headers)),[available])
 const fields=useMemo(()=>optionsFor(available),[available])
 const pending=useRef(0)
 const [prompt,confirm]=useState<{hit:Hit;column:string;preview:Preview;chosen:string[];mode:KeyMode}>()
 const [preview,showPreview]=useState<Preview>()
 const cell=query.linkedCell
 useEffect(()=>{
  let live=true
  showPreview(undefined)
  if(cell)engine<Preview>("linked_preview",{column:cell.column,targets:cell.targets,value:cell.value,keyMode:cell.keyMode,names}).then(res=>{if(live)showPreview(res)}).catch(()=>{})
  return ()=>{live=false;pending.current++}
 },[names,cell,revision])
 function select(hit:Hit,column:string,next=lookup){
  const rules=linkedRules(next,column)
  change({...query,filters:undefined,sort:undefined,linkedCell:{source:blockRef(hit),blocks:next.blocks,column,value:getValue(hit,column),matchMode:next.matchMode,...rules}},
   {...next,selected:{id:hit.id,row:hit.row,column,revision:revision!}})
  confirm(undefined)
 }
 async function choose(hit:Hit,column:string){
  if(revision===undefined)return
  const value=getValue(hit,column)
  if(!value.trim())return
  const id=++pending.current
  const {targets,targetRefs,keyMode}=linkedRules(lookup,column)
  if(targets?.length||targetRefs){select(hit,column);return}
  try{
   const preview=await engine<Preview>("linked_preview",{column,names,value,keyMode})
   if(id!==pending.current)return
   const mapped=new Set(preview.targets.map(t=>t.name))
   if(available.some(s=>s.headers.filter(n=>mapped.has(n)).length>1)){
    confirm({hit,column,preview,chosen:[],mode:keyMode})
   }else select(hit,column)
  }catch(e){if(id===pending.current)problem(String(e))}
 }
 function excludeBackup(){
  const blocks=available.filter(s=>!backup(s)).map(blockRef)
  change({...query,filters:undefined,sort:undefined,sheetScope:sheets(blocks),linkedCell:cell?{...cell,blocks,...linkedRules(lookup,cell.column,blocks)}:undefined},{...lookup,blocks})
 }
 const sources=available.map(label).join("\n")
 const note=available.length===1?"查 "+label(available[0]):(lookup.blocks?"已选 ":"将查其余 ")+sheets(available).length+" 张 · "+available.length+" 个表块"
 const description=preview&&cell?cell.column+" "+preview.rule+"「"+preview.key+"」 · "+(lookup.matchMode==="exact"?"整格":"包含")+" → "+(preview.targets.map(t=>t.name+"（"+t.rule+"）").join("、")||"未找到对应列"):"左侧单击联查，右侧单击仅复制值，右键查看更多操作"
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
   <div className="line linked-scope-note">
    <span className={"clip grow"+(backups.length?" warn":"")} title={sources}>
     {note}{!!backups.length&&" · 含"+backupName(backups[0])}</span>
    {!!backups.length&&<button disabled={backups.length===available.length} onClick={excludeBackup}>排除疑似备份</button>}
   </div>
   <div className="linked-key clip" title={description}>{description}</div>
   {prompt&&<Modal title="确认对应列" close={()=>confirm(undefined)}>
    <p>同一表块有多个对应列。{prompt.column} · {prompt.preview.rule}「{prompt.preview.key}」，请勾选本次联查使用的列。</p>
    <ModeSelect mode={prompt.mode} set={mode=>confirm({...prompt,mode})}/>
    <div className="linked-fields">{fields.filter(f=>prompt.preview.targets.some(t=>t.name===f.field.name)).map(f=>
     <TargetOption key={f.id} item={f} checked={prompt.chosen.includes(f.id)}
      select={v=>confirm({...prompt,chosen:v?[...prompt.chosen,f.id]:prompt.chosen.filter(id=>id!==f.id)})}
      hint={prompt.mode==="auto"?prompt.preview.targets.find(t=>t.name===f.field.name)?.rule:keyModes[prompt.mode]}/>)}</div>
    <div className="buttons"><button onClick={()=>confirm(undefined)}>取消</button>
     <button disabled={!prompt.chosen.length} className="primary" onClick={()=>select(prompt.hit,prompt.column,bindFields(lookup,prompt.column,fields.filter(f=>prompt.chosen.includes(f.id)).map(f=>f.field),prompt.mode))}>确认并联查</button></div>
   </Modal>}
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
