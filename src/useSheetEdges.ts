import {useLayoutEffect,type RefObject} from "react"

// The sticky actions column can cover only the last digits of a number.
// Limit text to the actually visible width, leaving the column geometry alone.
export function useSheetEdges(ref:RefObject<HTMLDivElement>,disabled:boolean,top:number,bottom:number,left:number,right:number,columns:string[],width?:Record<string,number>){
 useLayoutEffect(()=>{
  const el=ref.current, table=el?.querySelector("table")
  if(!el||!table||disabled)return
  const head=table.querySelector("th.lead"),tail=table.querySelector("th.trail")
  if(!head||!tail)return
  const tip=document.createElement("div")
  tip.className="result-tip rc-cell-tip"
  let frame=0
  let affected:HTMLElement[]=[]
  function reset(){
   for(const td of affected){td.style.removeProperty("--rc-visible");td.style.removeProperty("--rc-start");delete td.dataset.cut}
   affected=[]
  }
  const update=()=>{
   frame=0
   const l=head.getBoundingClientRect().right,r=tail.getBoundingClientRect().left
   const edges=Array.from(table.querySelectorAll<HTMLTableCellElement>("th[data-field]")).map(th=>({index:th.cellIndex,box:th.getBoundingClientRect()}))
    .filter(({box:b})=>b.left<r&&b.right>l&&(b.left<l-1||b.right>r+1))
   reset()
   if(el.scrollLeft+el.clientWidth<el.scrollWidth-1)el.dataset.more="right"
   else delete el.dataset.more
   if(el.scrollLeft>1)el.dataset.prev="left"
   else delete el.dataset.prev
   for(const {index,box} of edges){
    const available=Math.max(0,Math.floor(Math.min(r,box.right)-Math.max(l,box.left)))
    const clipped=box.left<l-1
    for(const row of table.tBodies[0]?.rows??[]){
     const td=row.cells[index]
     if(!td?.classList.contains("cell"))continue
     td.dataset.cut=clipped?"start":available<33?"narrow":"end"
     td.style.setProperty("--rc-visible",Math.max(0,available-14)+"px")
     td.style.setProperty("--rc-start",Math.max(0,Math.ceil(l-box.left))+"px")
     affected.push(td)
    }
   }
   const active=document.activeElement
   if(active instanceof HTMLElement&&active.matches("td.cell:focus-visible")&&el.contains(active)){
    const rect=active.getBoundingClientRect(),view=el.getBoundingClientRect()
    if(rect.bottom>view.top&&rect.top<view.bottom&&rect.left<r&&rect.right>l)reveal(active)
   }
  }
  const request=()=>{
   tip.remove()
   if(!frame)frame=requestAnimationFrame(update)
  }
  const show=(e:Event)=>{
   const td=(e.target as HTMLElement).closest<HTMLElement>("td.cell")
   if(td)reveal(td)
  }
  function reveal(td:HTMLElement){
   if(!td.title)return
   const val=td.querySelector<HTMLElement>(".rc-value")
   if(!td.dataset.cut&&val&&val.scrollWidth<=val.clientWidth)return
   const rect=td.getBoundingClientRect()
   tip.textContent=td.dataset.field+"　"+td.title
   document.body.appendChild(tip)
   tip.style.left=Math.max(6,Math.min(innerWidth-tip.offsetWidth-6,rect.left))+"px"
   tip.style.top=Math.max(6,rect.bottom+tip.offsetHeight+8>innerHeight?rect.top-tip.offsetHeight-4:rect.bottom+4)+"px"
  }
  const hide=()=>tip.remove()
  const obs=new ResizeObserver(request)
  obs.observe(el);obs.observe(table)
  el.addEventListener("scroll",request)
  el.addEventListener("focusin",show)
  el.addEventListener("focusout",hide)
  el.addEventListener("mouseover",show)
  el.addEventListener("mouseout",hide)
  document.addEventListener("scroll",hide,true)
  update()
  return ()=>{
   cancelAnimationFrame(frame);obs.disconnect();reset();hide();delete el.dataset.more;delete el.dataset.prev
   el.removeEventListener("scroll",request);el.removeEventListener("focusin",show);el.removeEventListener("focusout",hide)
   el.removeEventListener("mouseover",show);el.removeEventListener("mouseout",hide)
   document.removeEventListener("scroll",hide,true)
  }
 },[ref,disabled,top,bottom,left,right,columns,width])
}
