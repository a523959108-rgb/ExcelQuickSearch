import type {SnapshotFieldMapping} from "../contracts/ipc"
import type {Choice,Compare,Hit} from "./data"

type Snapshot=Pick<Hit,"headers"|"projection">

export function hasMissingSnapshotFields(row:Snapshot){
 if(!row.projection?.length)return false
 const names=new Set(row.headers)
 return row.projection.some(name=>!names.has(name))
}

const checkLabels={unchanged:"一致",moved:"位置变化",modified:"内容有变化",reordered:"结构变化 · 列顺序调整",missing:"原记录缺失",ambiguous:"无法唯一确认",unverified:"暂不能核对"}
export function snapshotReview(before:Snapshot,{status,moved}:Pick<Compare,"status"|"moved">){
 const manual=status==="missing"||status==="ambiguous"
 const repair=status==="unchanged"&&hasMissingSnapshotFields(before)
 const label=repair?"需修正交付字段":checkLabels[status]+(moved&&status!=="moved"?" · 位置变化":"")
 const action=repair?"修正交付字段":manual?"手动关联此记录":status==="reordered"?"确认新列顺序":
  status==="modified"||status==="moved"?"更新为最新值":undefined
 return {manual,repair,label,action}
}

// Some older pins have no explicit projection. Restrict them to their original
// headers so a new column never enters copy/export simply because it appeared.
export function snapshotFields(before:Snapshot,headers:string[],choices:ReadonlyMap<string,string|null>){
 const original=before.projection?.length?before.projection:before.headers
 const current=new Set(headers)
 const missing=original.filter(name=>!current.has(name))
 const kept=new Set(original.filter(name=>current.has(name)))
 const available=headers.filter(name=>!kept.has(name))
 const mappings:SnapshotFieldMapping[]=[]
 const used=new Set<string>()
 for(const from of missing){
  const to=choices.get(from)
  if(to===undefined)continue
  if(to!==null){
   if(!current.has(to)||kept.has(to)||used.has(to))continue
   used.add(to)
  }
  mappings.push({from,to})
 }
 const count=kept.size+used.size
 return {missing,available,used,mappings,count,ready:count>0&&mappings.length===missing.length}
}

// Explicitly selected cells take precedence over the saved projection. Preserve
// only those same cells after a replacement, never promote an empty range to a row.
export function remapSnapshotChoice(choice:Choice,id:number,headers:string[],mappings:SnapshotFieldMapping[]):Choice{
 const selected=choice.cells[id]
 if(!selected?.length)return choice
 const names=new Set(headers),mapping=new Map(mappings.map(({from,to})=>[from,to]))
 const fields=new Set<string>()
 for(const name of selected){
  const next=names.has(name)?name:mapping.get(name)
  if(next&&names.has(next))fields.add(next)
 }
 const cells={...choice.cells}
 if(fields.size){
  cells[id]=[...fields]
  return {...choice,cells}
 }
 delete cells[id]
 return {ids:choice.ids.filter(n=>n!==id),cells}
}
