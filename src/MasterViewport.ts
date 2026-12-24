import {useLayoutEffect,useMemo,useRef,useState,type KeyboardEvent} from "react"
import type {MasterLayout} from "./MasterColumns"
import type {Hit} from "./data"

// Reserve room for at least one scrollable column even after a window resize.
const rowWidth=62
const minimumFrozen=74
const overscan=3

export function masterWidths(viewport:number,total:number,frozen:number){
  const space=Math.max(viewport-rowWidth,0)
  const fits=frozen===total&&total*minimumFrozen<=space
  const fixed=fits?total:Math.min(frozen,Math.max(0,Math.floor((space-84)/minimumFrozen)))
  const pinWidth=fits?Math.floor(space/Math.max(1,total)):Math.min(132,Math.floor((space-84)/Math.max(1,fixed)))
  const left=rowWidth+fixed*pinWidth
  const width=Math.max(124,Math.floor((viewport-left)/Math.max(1,total-fixed)))
  return {fixed,left,pinWidth,width,rowWidth,tableWidth:left+width*(total-fixed)}
}

// Find the column containing x, including when the viewport starts in the
// middle of a long, manually widened cell.
function columnAt(edges:number[],x:number){
  let lo=0,hi=edges.length-1
  while(lo<hi){
    const mid=(lo+hi)>>>1
    if(edges[mid+1]<=x)lo=mid+1
    else hi=mid
  }
  return lo
}

// Keep one small window over the scrollable columns. Frozen columns and row
// numbers stay mounted. Each gap is one inert cell with the omitted width.
export function useMasterViewport(layout:MasterLayout,rows:Hit[],widths:Record<string,number>){
  const scroller=useRef<HTMLDivElement>(null)
  const [viewport,resize]=useState(420)
  const [range,setRange]=useState({first:0,last:0,fixed:0})
  const {columns,frozen}=layout
  const count=columns.length
  const {edges,fixed}=useMemo(()=>{
    const defaults=masterWidths(viewport,count,frozen.length)
    const edges=[rowWidth]
    columns.forEach(({name},i)=>{
      const w=widths[name]
      const width=typeof w==="number"?w:i<defaults.fixed?defaults.pinWidth:defaults.width
      edges.push(edges[i]+width)
    })
    // A manual width can move a frozen column beyond the pane. Keep its
    // chosen width and let it scroll until the pane has room to pin it again.
    let fixed=frozen.length
    if(fixed<count||edges[count]>viewport){
      while(fixed>0&&edges[fixed]>viewport-84)fixed--
    }
    return {edges,fixed}
  },[columns,count,frozen.length,viewport,widths])
  const left=edges[fixed],tableWidth=edges[count]
  useLayoutEffect(()=>{
    const el=scroller.current!
    const size=()=>resize(el.clientWidth)
    const observer=new ResizeObserver(size)
    observer.observe(el)
    size()
    return ()=>observer.disconnect()
  },[])

  // When widening a frozen column releases it, keep its resize handle on
  // screen even if the user was scrolled to the far end of a wide sheet.
  const released=fixed<range.fixed
  useLayoutEffect(()=>{
    const el=scroller.current!
    if(released)el.scrollLeft=0
    const scroll=()=>{
      const first=count>16?columnAt(edges,left+el.scrollLeft):0
      const last=count>16?columnAt(edges,viewport+el.scrollLeft):count
      setRange(old=>old.first===first&&old.last===last&&old.fixed===fixed?old:{first,last,fixed})
    }
    scroll()
    if(count<=16)return
    el.addEventListener("scroll",scroll,{passive:true})
    return ()=>el.removeEventListener("scroll",scroll)
  },[count,edges,fixed,left,viewport,released])

  const from=count>16&&!released?Math.min(count,Math.max(fixed,range.first-overscan)):fixed
  const last=released?columnAt(edges,viewport):range.last
  const end=count>16?Math.max(from,Math.min(count,last+1+overscan)):count
  const before=edges[from]-left,after=tableWidth-edges[end]
  function revealStart(name:string){
    const position=columns.findIndex(c=>c.name===name)
    const el=scroller.current
    if(el&&position>=fixed&&edges[position]<left+el.scrollLeft)el.scrollLeft=edges[position]-left
  }
  const shown=useMemo(()=>{
    const visible=(column:MasterLayout["columns"][number],pos:number)=>({
      ...column,pos,width:edges[pos+1]-edges[pos],style:pos<fixed?{left:edges[pos]}:undefined,
      className:pos<fixed?"ls-fixed"+(pos===fixed-1?" ls-edge":""):"",
    })
    return [
      ...columns.slice(0,fixed).map(visible),
      ...columns.slice(from,end).map((column,i)=>visible(column,from+i)),
    ]
  },[columns,fixed,edges,from,end])

  // Key presses may target a column outside the rendered range. Scroll first,
  // then restore focus once React has mounted the new window.
  const pending=useRef<{r:number;c:number}>()
  function focus(){
    const target=pending.current
    if(!target)return
    const el=scroller.current!
    const button=el.querySelector<HTMLButtonElement>('tr[data-row="'+target.r+'"] td[data-col="'+target.c+'"] button')
    if(!button)return
    pending.current=undefined
    button.focus({preventScroll:true})
    const rect=button.getBoundingClientRect(),view=el.getBoundingClientRect()
    if(rect.top<view.top+33)el.scrollTop+=rect.top-view.top-33
    else if(rect.bottom>view.top+el.clientHeight)el.scrollTop+=rect.bottom-view.top-el.clientHeight
  }
  useLayoutEffect(focus,[shown])
  useLayoutEffect(()=>{pending.current=undefined},[columns,rows])
  function moveFocus(e:KeyboardEvent<HTMLTableElement>){
    if(!(e.target instanceof HTMLButtonElement)||e.altKey||e.metaKey||e.ctrlKey)return
    const cell=e.target.closest("td"),row=cell?.closest("tr")
    if(!cell||!row)return
    let r=Number(row.dataset.row),c=Number(cell.dataset.col),dx=0,dy=0
    switch(e.key){
      case "ArrowUp":dy=-1;break
      case "ArrowDown":dy=1;break
      case "ArrowLeft":dx=-1;break
      case "ArrowRight":dx=1;break
      case "Home":c=-1;dx=1;break
      case "End":c=count;dx=-1;break
      default:return
    }
    e.preventDefault()
    for(r+=dy,c+=dx;rows[r]&&columns[c];r+=dy,c+=dx){
      if(!rows[r].values[columns[c].index]?.trim())continue
      const el=scroller.current!
      if(c>=fixed){
        const start=edges[c]-left
        if(start<el.scrollLeft||edges[c+1]-edges[c]>viewport-left)el.scrollLeft=start
        else if(edges[c+1]>el.scrollLeft+viewport)el.scrollLeft=edges[c+1]-viewport
      }
      pending.current={r,c}
      focus()
      return
    }
  }
  return {scroller,shown,fixed,left,before,after,rowWidth,tableWidth,moveFocus,revealStart}
}
