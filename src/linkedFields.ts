import type {BlockRef,KeyMode,Lookup,Source,TargetRef} from "./data"

const blockKey=({fileId,sheet,block}:BlockRef)=>JSON.stringify([fileId,sheet,block])
export const fieldId=({fileId,sheet,block,index,name}:TargetRef)=>JSON.stringify([fileId,sheet,block,index,name])
const ref=({fileId,sheet,block}:BlockRef,name:string,index:number)=>({fileId,sheet,block,index,name})
export const keyModes:Record<KeyMode,string>={auto:"自动判断",whole:"整格",name:"取名称",code:"取编码"}
export const optionsFor=(sources:Source[])=>sources.flatMap(source=>source.headers.map((name,index)=>{
 const field=ref(source,name,index)
 return {id:fieldId(field),field,source}
}))
export function bindFields(lookup:Lookup,column:string,refs:TargetRef[],mode:KeyMode):Lookup{
 const mappings={...lookup.mappings},targetRefs={...lookup.targetRefs},keyModesByField={...lookup.keyModes}
 if(refs.length){
  mappings[column]=[...new Set(refs.map(r=>r.name))]
  targetRefs[column]=refs
 }else{
  delete mappings[column]
  delete targetRefs[column]
 }
 if(mode==="auto")delete keyModesByField[column]
 else keyModesByField[column]=mode
 return {...lookup,mappings,targetRefs,keyModes:keyModesByField}
}
// Missing references are deliberately distinct from automatic matching.
// Older saved plans used exact header names without per-block coordinates.
export function linkedRules(lookup:Lookup,column:string,sources:BlockRef[]|undefined=lookup.blocks){
 const names=Object.hasOwn(lookup.mappings,column)?lookup.mappings[column]:undefined
 const rules=lookup.targetRefs, modes=lookup.keyModes
 const stored=rules&&Object.hasOwn(rules,column)?rules[column]:undefined
 const allowed=sources&&new Set(sources.map(blockKey))
 const targetRefs=allowed?stored?.filter(r=>allowed.has(blockKey(r))):stored
 const keyMode=modes&&Object.hasOwn(modes,column)?modes[column]:"auto" as const
 const targets=targetRefs?[...new Set(targetRefs.map(r=>r.name))]:names
 return {targets,targetRefs,keyMode}
}
export function matchedNames(lookup:Lookup,column:string,source:Source,automatic:string[]){
 const {targetRefs,targets}=linkedRules(lookup,column,[source])
 if(targetRefs)return targetRefs.filter(r=>source.headers[r.index]===r.name).map(r=>r.name)
 return targets?targets.filter(name=>source.headers.includes(name)):automatic
}
export function relocateFields(lookup:Lookup,parts:{ref:BlockRef}[],resolved:(Source|undefined)[]){
 const refs:Record<string,TargetRef[]>={}
 const byId=new Map(parts.map((part,i)=>[blockKey(part.ref),resolved[i]]))
 for(const [column,fields] of Object.entries(lookup.targetRefs??{})){
  const next:TargetRef[]=[]
  for(const field of fields){
   const target=byId.get(blockKey(field))
   if(!target||target.headers[field.index]!==field.name)return undefined
   next.push(ref(target,field.name,field.index))
  }
  if(!next.length)return undefined
  refs[column]=next
 }
 return refs
}
export function inScope(lookup:Lookup,blocks:BlockRef[]){
 let next={...lookup,blocks}
 for(const column of Object.keys(lookup.targetRefs??{})){
  const {targetRefs,keyMode}=linkedRules(lookup,column,blocks)
  if(!targetRefs?.length)return undefined
  next={...bindFields(next,column,targetRefs,keyMode),blocks}
 }
 return next
}
