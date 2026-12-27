import type {Choice,Hit} from "./data"

// ids includes both whole rows and explicit cell ranges. Absence of an
// entry in cells is meaningful only for an id that is already selected.
export function toggleRows(sel:Choice,ids:number[],checked:boolean,invert=false):Choice{
 const set=new Set(sel.ids),cells={...sel.cells}
 for(const id of ids){
  const add=invert?!set.has(id):checked
  if(add)set.add(id);else set.delete(id)
  delete cells[id]
 }
 return {ids:[...set],cells}
}

export function selectCells(sel:Choice,ids:number[],cols:string[],append:boolean):Choice{
 const selected=new Set(append?sel.ids:[])
 const cells:Choice["cells"]=append?{...sel.cells}:{}
 for(const id of ids){
  if(selected.has(id)&&!cells[id])continue
  cells[id]=[...new Set([...(cells[id]??[]),...cols])]
  selected.add(id)
 }
 return {ids:[...selected],cells}
}

type CheckState=boolean|"mixed"
export function rowCheck(id:number,selected:ReadonlySet<number>,cells:Choice["cells"]):CheckState{
 return !selected.has(id)?false:cells[id]?"mixed":true
}

export function groupCheck(ids:number[],selected:ReadonlySet<number>,cells:Choice["cells"]):CheckState{
 if(!ids.length||!selected.size)return false
 const first=rowCheck(ids[0],selected,cells)
 if(first==="mixed")return "mixed"
 for(let i=1;i<ids.length;i++){
  if(rowCheck(ids[i],selected,cells)!==first)return "mixed"
 }
 return first
}

export function selectionCounts(choice:Choice){
 let rows=0,cells=0
 for(const id of choice.ids){
  if(choice.cells[id])cells+=choice.cells[id].length
  else rows++
 }
 return {rows,cells}
}

export function pruneSnapshotChoice(choice:Choice,hits:Pick<Hit,"id"|"headers">[]):Choice{
 if(!choice.ids.length)return {ids:[],cells:{}}
 const live=new Map(hits.map(h=>[h.id,h.headers]))
 const cells:Choice["cells"]={},ids:number[]=[]
 for(const id of choice.ids){
  const headers=live.get(id)
  if(!headers)continue
  if(choice.cells[id]){
   const available=new Set(headers)
   const remaining=choice.cells[id].filter(name=>available.has(name))
   // Removing the final cell must not turn this into a whole-row selection.
   if(!remaining.length)continue
   cells[id]=remaining
  }
  ids.push(id)
 }
 return {ids,cells}
}
