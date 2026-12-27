import {useMemo,useState} from "react"
import {relocateFields,inScope} from "./linkedFields"
import {Modal} from "./Chrome"
import {SheetTree} from "./SheetTree"
import {scopedCatalog} from "./PrimaryDialog"
import {num,sheetLabel,schema,visible,type Source,type BlockRef,type SheetRef,type Lookup,type LookupPreset,type Patch,type UI,type Query,type Page} from "./data"

export const sheetId=({fileId,sheet}:SheetRef)=>JSON.stringify([fileId,sheet])
export const blockId=({fileId,sheet,block}:BlockRef)=>JSON.stringify([fileId,sheet,block])
export const blockRef=({fileId,sheet,block}:BlockRef)=>({fileId,sheet,block})
const isBackup=(name:string)=>/备份|副本|旧版|历史版|已归档|backup|\.bak\b/i.test(name)
export const backupName=(s:Source)=>isBackup(s.sheet)?s.sheet:isBackup(s.file)?s.file:""
export const backup=(s:Source)=>!!backupName(s)
export const label=(s:Source)=>s.file+" / "+sheetLabel(s)
export function sheets(sources:BlockRef[]){
 const byId=new Map<string,SheetRef>()
 for(const s of sources)byId.set(sheetId(s),{fileId:s.fileId,sheet:s.sheet})
 return [...byId.values()]
}
export function targetCatalog(catalog:Source[],lookup:Lookup,query:Query){
 const selected=lookup.blocks&&new Set(lookup.blocks.map(blockId))
 const sourceId=blockId(lookup.source)
 return scopedCatalog(catalog,query).filter(s=>blockId(s)!==sourceId&&(!selected||selected.has(blockId(s))))
}

export function TargetDialog({others,query,page,lookup,source,apply,close}:{
 source?:Source
 others:Source[];query:Query;page?:Page;lookup:Lookup;apply:(blocks?:BlockRef[])=>void;close:()=>void
}){
 const [draft,setDraft]=useState(query)
 const [excluded,omit]=useState(()=>{
  const ids=lookup.blocks&&new Set(lookup.blocks.map(blockId))
  return new Set(scopedCatalog(others,query).filter(s=>ids&&!ids.has(blockId(s))).map(blockId))
 })
 const partial=useMemo(()=>{
  const counts=new Map<string,number>()
  for(const s of others)counts.set(sheetId(s),(counts.get(sheetId(s))??0)+1)
  return new Set([...counts].filter(([,n])=>n>1).map(([k])=>k))
 },[others])
 const available=scopedCatalog(others,draft)
 const selected=available.filter(s=>!excluded.has(blockId(s)))
 const blocks=available.filter(s=>partial.has(sheetId(s))||sheetId(s)===sheetId(lookup.source))
 const backups=selected.filter(backup)
 return <Modal title="选择联查目标表" close={close}>
  <p>排除主表块「{source?sheetLabel(source):lookup.source.sheet}」。未勾选工作表时查询其余全部表。已选 {num(selected.length)} 个表块。</p>
  <div className="linked-tree"><SheetTree catalog={others} page={draft.sheetScope===query.sheetScope?page:undefined} query={draft}
    apply={q=>{setDraft(q);omit(new Set(scopedCatalog(others,q).map(blockId).filter(id=>excluded.has(id))))}} close={close}/></div>
  {!!blocks.length&&<div className="linked-blocks">
   {blocks.map(s=><label key={blockId(s)} title={s.path+"\n"+s.headers.join(" · ")}>
    <input type="checkbox" checked={!excluded.has(blockId(s))} onChange={e=>{
     const next=new Set(excluded)
     if(e.target.checked)next.delete(blockId(s));else next.add(blockId(s))
     omit(next)
    }}/>{label(s)} · {num(s.rows??0)} 行</label>)}
  </div>}
  {!!backups.length&&<div className="line warn"><span className="clip grow" title={backups.map(label).join("\n")}>疑似备份或历史版本 · {label(backups[0])}</span>
   <button disabled={backups.length===selected.length} onClick={()=>{
    const keep=selected.filter(s=>!backup(s))
    setDraft({...draft,sheetScope:sheets(keep)})
   }}>排除疑似备份</button></div>}
  <div className="buttons"><button onClick={()=>{setDraft({...draft,sheetScope:undefined});omit(new Set())}}>全部其他表</button>
   <div className="grow"/><button onClick={close}>取消</button>
   <button className="primary" disabled={!selected.length} onClick={()=>apply(draft.sheetScope||excluded.size?selected.map(blockRef):undefined)}>应用范围</button>
  </div>
 </Modal>
}

type PresetProps={lookup:Lookup;source?:Source;targets:Source[];catalog:Source[];query:Query;pref:UI;patch:Patch;notify:(msg:string)=>void;close:()=>void;change:(q:Query,l:Lookup)=>void}
export function PresetDialog({source,lookup,targets,query,catalog,pref,patch,change,notify,close}:PresetProps){
 const saved=pref.lookupPresets??[]
 const [name,type]=useState("")
 const [current,pick]=useState("")
 const [replace,assign]=useState<Record<number,string>>({})
 const [editing,edit]=useState<number>()
 const preset=saved.find(s=>s.name===current)
 const parts=preset?.parts??[]
 const entries=useMemo(()=>new Map(catalog.map(s=>[blockId(s),s])),[catalog])
 const resolved=parts.map(({ref,path},i)=>{
  const s=entries.get(replace[i]??blockId(ref))
  return replace[i]||s?.path===path?s:undefined
 })
 const valid=resolved.filter((s):s is Source=>!!s)
 const missing=valid.length!==parts.length
 const duplicate=new Set(valid.map(blockId)).size!==valid.length
 const sourceHeaders=new Set(resolved[0]?.headers)
 const fields=new Set(resolved.slice(1).flatMap(s=>s?.headers??[]))
 const lostFilters=preset?.lookup.sourceFilters?.filter(f=>!sourceHeaders.has(f.column))??[]
 const refs=preset?relocateFields(preset.lookup,parts,resolved):{}
 const lostMappings=Object.entries(preset?.lookup.mappings??{}).filter(([name,cols])=>!sourceHeaders.has(name)||cols.some(n=>!fields.has(n)))
 function save(){
  if(!source||!name.trim()||!targets.length)return
  const scoped=inScope(lookup,targets.map(blockRef))
  if(!scoped){notify("手动指定的列已不在目标范围内，请重新选择对应列");return}
  const next:LookupPreset={
   name:name.trim(),lookup:{...scoped,selected:undefined},
   parts:[source,...targets].map((s,i)=>({ref:blockRef(s),path:s.path,headers:s.headers,order:i?visible(s,pref.columns):undefined})),
   master:pref.masterColumns?.[blockId(source)],hideEmpty:pref.lookupHideEmpty,visibleOnly:query.visibleOnly,onlineOnly:query.onlineOnly
  }
  patch({lookupPresets:[...saved.filter(p=>p.name!==next.name),next]})
  close();notify("已保存联查方案「"+next.name+"」")
 }
 function restore(){
  if(!preset||!refs||missing||duplicate||!valid[0]||lostFilters.length||lostMappings.length)return
  const [main,...rest]=valid
  const source=blockRef(main),blocks=rest.map(blockRef)
  const columns={...pref.columns},masterColumns={...pref.masterColumns}
  if(preset.master)masterColumns[blockId(source)]=preset.master
  else delete masterColumns[blockId(source)]
  rest.forEach((s,i)=>{
   const order=parts[i+1].order?.filter(n=>s.headers.includes(n))
   columns[schema(s)]={...columns[schema(s)],order}
  })
  patch({lookupSource:source,columns,masterColumns,lookupHideEmpty:preset.hideEmpty})
  change({query:"",groupBy:query.groupBy,sheetScope:sheets(blocks),onlineOnly:preset.onlineOnly,visibleOnly:preset.visibleOnly},
   {...preset.lookup,targetRefs:refs,source,blocks,selected:undefined})
  close();notify("已应用联查方案「"+preset.name+"」")
 }
 return <Modal title="联查方案" close={close}>
  <p>保存主表、目标表块、匹配规则、固定筛选和显示列。只保存在本机资料库，切换版本可重新指定文件。</p>
  <div className="line"><input className="txt grow" maxLength={80} placeholder="例如 北区机会点 → 合同 → 回款" aria-label="联查方案名" value={name} onChange={e=>type(e.target.value)}/>
   <button onClick={save} disabled={!name.trim()||!source||!targets.length}>{saved.some(p=>p.name===name.trim())?"覆盖同名方案":"保存当前方案"}</button></div>
  {!!saved.length&&<>
   <div className="line linked-preset"><select className="grow" aria-label="已保存方案" value={current} onChange={e=>{pick(e.target.value);assign({});edit(undefined)}}>
    <option value="">请选择要复用的方案</option>{saved.map(s=><option key={s.name}>{s.name}</option>)}</select>
    <button disabled={!preset} onClick={()=>{patch({lookupPresets:saved.filter(s=>s!==preset)});pick("")}}>删除方案</button>
   </div>
   {preset&&<>
    <div className="linked-plan">
     {parts.map((part,i)=>{
      const src=resolved[i],original=new Set(part.headers),updated=new Set(src?.headers)
      const removed=part.headers.filter(n=>!updated.has(n)),added=src?.headers.filter(n=>!original.has(n))??[]
      const hint=src?label(src):"原表不可用 · "+sheetLabel({...part.ref,path:part.path})
      return <div key={i}>
       <div className="line">{i?"目标 "+i:"主表"}
        {editing===i?<select autoFocus className="grow" aria-label={"方案来源 "+i} title={src?.path??part.path} value={src?blockId(src):""} onChange={e=>{assign({...replace,[i]:e.target.value});edit(undefined)}}>
         <option value="" disabled>{hint}</option>
         {catalog.map(s=><option key={blockId(s)} value={blockId(s)}>{label(s)}　{s.path}</option>)}
        </select>:<span className="grow clip" title={src?.path??part.path}>{hint}</span>}
        <button className="bare" onClick={()=>edit(editing===i?undefined:i)}>{editing===i?"取消":"换表"}</button>
       </div>
       {src&&(removed.length||added.length||schema(src)!==schema(part))?<small className="warn">表头有变动　{removed.length?"缺少 "+removed.join("、"):""} {added.length?"新增 "+added.join("、"):""}{!removed.length&&!added.length?"列顺序变化":""}</small>:null}
      </div>
     })}
    </div>
    <small>搜索词「{preset.lookup.filter||"不限"}」 · {preset.lookup.sourceFilters?.length??0} 列筛选 · {Object.keys(preset.lookup.mappings).length} 条手动映射 · 恢复相同表头的显示列</small>
    {(!refs||missing||duplicate||lostFilters.length>0||lostMappings.length>0)&&<p className="warn">{missing?"请重新指定缺失的表块":duplicate?"同一表块不可重复选择":"筛选列或手动映射列已缺失或移位，请更换来源或另存方案。"}</p>}
   </>}
  </>}
  <div className="buttons"><button onClick={close}>关闭</button>
   <button disabled={!preset||!refs||missing||duplicate||!!lostFilters.length||!!lostMappings.length} className="primary" onClick={restore}>确认复用</button></div>
 </Modal>
}
