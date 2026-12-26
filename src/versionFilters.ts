import type {VersionChangeKind,VersionFieldChanges,VersionPage} from "../contracts/ipc"

export type VersionView=VersionChangeKind|"differences"
export const versionViews:Record<VersionView,string>={
 all:"全部记录",differences:"仅看差异",modified:"字段有修改",
 net:"首尾值不同",restored:"曾还原",rows:"整行增删",pending:"待核对"
}
export const valueView=(v:VersionView)=>v==="modified"||v==="net"||v==="restored"
export function changeCount(item:VersionFieldChanges,view:VersionView){
 return view==="net"?item.net:view==="restored"?item.restored:item.changedCells
}
export function rankedChanges(items:VersionFieldChanges[],view:VersionView){
 return [...items].sort((a,b)=>changeCount(b,view)-changeCount(a,view)||b.changes-a.changes||a.column-b.column)
}

export function copyChanges(page:VersionPage){
 const rows:string[][]=[]
 for(const row of page.rows)row.cells.forEach((c,i)=>{
  if(c.count&&!c.excluded)rows.push([row.key,page.headers[i],String(c.count),...c.values.map(v=>v??"（缺失）")])
 })
 return rows
}

// The engine only counts returns observed in a continuous history from V1.
export function returnedToFirst(values:(string|null)[],index:number){
 return index>1&&values[index]===values[0]&&values[index-1]!==values[0]&&
  values.slice(0,index+1).every(v=>v!==null)
}

// Show the shortest distinguishable path for identically named workbooks.
export function versionDirectories(sources:{file:string;path:string}[]){
 const directories=sources.map(s=>s.path.slice(0,-s.file.length).split(/[\\/]+/).filter(Boolean))
 return sources.map((source,i)=>{
  const others=directories.filter((_,j)=>j!==i&&sources[j].file.toLowerCase()===source.file.toLowerCase())
  if(!others.length)return ""
  const parts=directories[i]
  for(let n=1;n<=parts.length;n++){
   const suffix=parts.slice(-n).join("/")
   if(!others.some(dir=>dir.slice(-n).join("/").toLowerCase()===suffix.toLowerCase()))return suffix
  }
  return source.path.slice(0,-source.file.length)
 })
}
