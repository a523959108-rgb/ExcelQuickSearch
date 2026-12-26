import type {Group,Hit} from "./data"

// Remember only column metadata, never rows, and only within this tab's filter session.
// A removed group still needs its explicit projection when exporting prior selections.
export function filterGroups(previous:Group[]|undefined,groups:Group[]|undefined){
 if(!previous?.length)return groups
 if(!groups?.length)return previous
 const all=new Map(previous.map(g=>[g.key,g]))
 for(const g of groups){
  const old=all.get(g.key)
  if(!old)all.set(g.key,g)
  else if(g.key==="union"&&g.headers.length>old.headers.length)all.set(g.key,g)
 }
 return [...all.values()]
}

export function columnMap(groups:Group[]|undefined,columns:(group:Group)=>string[],before?:Group[]){
 const current=new Map(groups?.map(g=>[g.key,g]))
 // Full selection also includes rows that made a currently empty column non-empty.
 for(const g of before??[]){
  const now=current.get(g.key)
  if(!now||g.key!=="union"||g.headers.length>=now.headers.length)current.set(g.key,g)
 }
 return Object.fromEntries(Array.from(current,([key,g])=>[key,columns(g)]))
}

export function detailFields(hit:Pick<Hit,"group"|"headers"|"values">,columns:Record<string,string[]>){
 const indices=new Map(hit.headers.map((name,i)=>[name,i]))
 return (columns[hit.group]??hit.headers).map(name=>{
  const i=indices.get(name)
  return {name,value:i===undefined?"":hit.values[i]??""}
 })
}
