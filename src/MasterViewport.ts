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

// Keep one small window over the scrollable columns. Frozen columns and row
// numbers stay mounted. Each gap is one inert cell with the omitted width.
export function useMasterViewport(layout:MasterLayout,rows:Hit[]){
  const scroller=useRef<HTMLDivElement>(null)
  const [viewport,resize]=useState(420)
  const [start,setStart]=useState(0)
  const {columns,frozen}=layout
  const count=columns.length
  const {fixed,left,pinWidth,width,tableWidth}=masterWidths(viewport,count,frozen.length)
  useLayoutEffect(()=>{
    const el=scroller.current!
    const size=()=>resize(el.clientWidth)
    const scroll=()=>setStart(count>16?Math.floor(el.scrollLeft/width):0)
    const observer=new ResizeObserver(size)
    observer.observe(el)
    el.addEventListener("scroll",scroll,{passive:true})
    size();scroll()
    return ()=>{el.removeEventListener("scroll",scroll);observer.disconnect()}
  },[count,width])

  const span=count>16?Math.ceil((viewport-left)/width)+overscan+1:count
  const from=Math.min(Math.max(0,count-fixed-span),Math.max(0,start-overscan))
  const end=Math.min(count,fixed+start+span)
  const before=from*width,after=(count-end)*width
  const shown=useMemo(()=>{
    const visible=(column:MasterLayout["columns"][number],pos:number)=>({
      ...column,pos,style:pos<fixed?{left:rowWidth+pos*pinWidth}:undefined,
      className:pos<fixed?"ls-fixed"+(pos===fixed-1?" ls-edge":""):"",
    })
    return [
      ...columns.slice(0,fixed).map(visible),
      ...columns.slice(fixed+from,end).map((column,i)=>visible(column,fixed+from+i)),
    ]
  },[columns,fixed,pinWidth,from,end])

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
        const x=width*(c-fixed)
        if(x<el.scrollLeft)el.scrollLeft=x
        else if(x+width>el.scrollLeft+viewport-left)el.scrollLeft=x+width-viewport+left
      }
      pending.current={r,c}
      focus()
      return
    }
  }
  return {scroller,shown,fixed,left,before,after,rowWidth,width,pinWidth,tableWidth,moveFocus}
}
