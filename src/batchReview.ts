import type {LookupRow} from "./data"

export const reviewLabels={
 all:"全部",review:"待核对",many:"多条命中",none:"未命中",blank:"空行",
 incomplete:"回填不全",duplicate:"重复输入",ok:"已填完整"
}
export type ReviewFilter=keyof typeof reviewLabels
export function reviewRows(rows:LookupRow[]){
 const groups:Record<ReviewFilter,LookupRow[]>={all:rows,review:[],many:[],none:[],blank:[],incomplete:[],duplicate:[],ok:[]}
 for(const row of rows){
  if(row.duplicate)groups.duplicate.push(row)
  if(row.status==="one"&&!row.note)groups.ok.push(row)
  else{
   groups.review.push(row)
   groups[row.status==="one"?"incomplete":row.status].push(row)
  }
 }
 return groups
}

// Preserve input positions even when the reviewer is looking only at exceptions.
export function reviewTable(headers:string[],rows:LookupRow[],labels:string[],onlyValues=false){
 return {headers:onlyValues?labels:headers,rows:rows.map(r=>{
  const values=labels.map((_,i)=>r.output[i]??"")
  if(onlyValues)return values
  return [String(r.inputRow),r.raw,({blank:"空行",none:"未命中",one:"唯一命中",many:"多条命中"})[r.status],
    String(r.count),...values,r.duplicate?"是":"否",r.matched,r.note]
 })}
}
