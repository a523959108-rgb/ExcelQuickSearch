import type {VersionSource as Source} from "./VersionGrid"

export type Order="created"|"modified"|"manual"
export type Mapping=Record<string,Record<string,string>>
export type Plan={sources:Source[];order:Order;keys:string[];mapping?:Mapping;rowConfirmed?:boolean}
export const id=({fileId,sheet,block}:Source)=>JSON.stringify([fileId,sheet,block])
export const mapped=(s:Source,k:string,mapping?:Mapping)=>{
 const fields=mapping?.[id(s)]
 if(fields&&Object.hasOwn(fields,k))return fields[k]
 if(s.headers.includes(k))return k
 const clean=(v:string)=>v.normalize("NFKC").toLowerCase().replace(/[\s_-]/g,"").replace(/^crm/,"")
 const matches=s.headers.filter(h=>clean(h)===clean(k))
 return matches.length===1?matches[0]:""
}
export function refs({sources,keys,mapping}:Plan){
 return sources.map(s=>({fileId:s.fileId,sheet:s.sheet,block:s.block,memoryOnly:s.memoryOnly,mappedKeys:keys.map(k=>mapped(s,k,mapping))}))
}
export function valid(plan:Plan){
 return plan.sources.every(s=>{
  const actual=plan.keys.map(k=>mapped(s,k,plan.mapping))
  return new Set(actual).size===actual.length&&actual.every(h=>h&&s.headers.filter(n=>n===h).length===1)&&
   plan.keys.every(k=>!s.headers.includes(k)||actual.includes(k))
 })
}
export const canCompare=(p:Plan)=>p.sources.length>=2&&valid(p)&&(p.keys.length>0||p.rowConfirmed===true)

// A suggestion belongs in the picker only. On a different sheet, replay the
// previously approved physical name per workbook, including custom aliases.
export function transferPlan(plan:Plan,sources:Source[]):Plan{
 const pending:Plan={sources,order:plan.order,keys:[],rowConfirmed:false}
 const before=new Map(plan.sources.map(s=>[s.fileId,s]))
 if(sources.length!==plan.sources.length||before.size!==sources.length||new Set(sources.map(s=>s.fileId)).size!==sources.length)return pending
 if(sources.every(s=>before.has(s.fileId)&&id(s)===id(before.get(s.fileId)!))&&valid({...plan,sources}))return {...plan,sources}
 if(!plan.keys.length||!valid(plan))return pending
 const mapping:Mapping={}
 for(const s of sources){
  const prior=before.get(s.fileId)
  if(!prior)return pending
  mapping[id(s)]=Object.fromEntries(plan.keys.map(k=>[k,mapped(prior,k,plan.mapping)]))
 }
 const next={...pending,keys:plan.keys,mapping}
 return valid(next)?next:pending
}
