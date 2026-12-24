import {useLayoutEffect,useRef,type RefObject,type PointerEvent as ReactPointerEvent,type MouseEvent as ReactMouseEvent} from "react"
import "./ColumnDrag.css"

// Capture on the viewport. The original grip can leave the virtual window
// while scrolling a wide table, long before the user releases the pointer.
export function useColumnDrag(scroller:RefObject<HTMLDivElement>,columns:string[],
 move:(from:string,to:string)=>void,select:(column:string)=>void){
 const cancel=useRef<()=>void>()
 useLayoutEffect(()=>()=>cancel.current?.(),[columns])
 function start(e:ReactPointerEvent<HTMLElement>,from:string,click:()=>void){
  if(!scroller.current||!e.isPrimary||e.button!==0)return
  const sheet=scroller.current
  cancel.current?.()
  const grip=e.currentTarget.closest("th")!
  const listener=new AbortController()
  const {signal}=listener
  const {pointerId,clientX:startX,clientY:startY}=e
  sheet.setPointerCapture(pointerId)
  let x=startX,y=startY,dragging=false,frame=0
  const bubble=document.createElement("div")
  bubble.className="result-tip column-move-tip"
  let target:HTMLElement|undefined
  const sourceIndex=columns.indexOf(from)

  function indicate(next?:HTMLElement){
   if(dragging){
    const name=next?.dataset.field
    bubble.textContent=name?from+" → "+name+(columns.indexOf(name)>sourceIndex?"之后":"之前"):"松开取消"
    bubble.style.left=Math.max(4,Math.min(window.innerWidth-315,x+14))+"px"
    bubble.style.top=Math.max(6,Math.min(window.innerHeight-56,y+20))+"px"
   }
   if(next===target)return
   if(target)delete target.dataset.insert
   target=next
   if(target)target.dataset.insert=columns.indexOf(target.dataset.field!)>sourceIndex?"after":"before"
  }
  function update(release=false){
   frame=0
   const box=sheet.getBoundingClientRect()
   if(x<box.left||x>=box.right||y<box.top||y>=box.bottom+56){indicate();return}
   const left=sheet.querySelector("th.lead")?.getBoundingClientRect().right??box.left
   const right=sheet.querySelector("th.trail")?.getBoundingClientRect().left??box.right
   const hitX=Math.max(left+1,Math.min(right-1,x))
   let next:HTMLElement|undefined
   for(const th of sheet.querySelectorAll<HTMLElement>("th[data-field]")){
    const r=th.getBoundingClientRect()
    if(hitX>=r.left&&hitX<r.right&&th.dataset.field!==from){next=th;break}
   }
   indicate(next)
   const delta=x<left+32?-Math.min(20,Math.ceil(left+32-x)):x>right-32?Math.min(20,Math.ceil(x-right+32)):0
   if(!release&&delta&&(delta<0?sheet.scrollLeft>0:sheet.scrollLeft+sheet.clientWidth<sheet.scrollWidth)){
    sheet.scrollLeft+=delta
    frame=requestAnimationFrame(()=>update())
   }
  }
  function track(ev:PointerEvent){
   if(ev.pointerId!==pointerId)return
   x=ev.clientX;y=ev.clientY
   if(!dragging){
    if(Math.hypot(x-startX,y-startY)<5)return
    dragging=true
    document.body.appendChild(bubble)
    sheet.classList.add("moving-column")
    grip.classList.add("drag-source")
   }
   if(!frame)frame=requestAnimationFrame(()=>update())
  }
  function end(ev:PointerEvent){
   if(ev.pointerId!==pointerId)return
   track(ev)
   if(frame){cancelAnimationFrame(frame);update(true)}
   const to=target?.dataset.field
   cleanup()
   if(!dragging)click()
   else if(to)move(from,to)
  }
  function abort(ev:PointerEvent){if(ev.pointerId===pointerId)cleanup()}
  function key(ev:KeyboardEvent){
   if(ev.key==="Escape"){ev.preventDefault();ev.stopPropagation();cleanup()}
  }
  function cleanup(){
   cancel.current=undefined
   if(frame)cancelAnimationFrame(frame)
   indicate()
   sheet.classList.remove("moving-column")
   grip.classList.remove("drag-source")
   bubble.remove()
   listener.abort()
   if(sheet.hasPointerCapture(pointerId))sheet.releasePointerCapture(pointerId)
  }
  cancel.current=cleanup
  sheet.addEventListener("pointermove",track,{signal})
  sheet.addEventListener("pointerup",end,{signal})
  sheet.addEventListener("pointercancel",abort,{signal})
  sheet.addEventListener("lostpointercapture",abort,{signal})
  window.addEventListener("blur",cleanup,{signal})
  window.addEventListener("keydown",key,{signal,capture:true})
 }
 return (name:string,click=()=>select(name))=>({
  title:"选择整列 "+name+" · 拖动调整列序，Esc 取消",
  "aria-label":"选择整列 "+name,
  onPointerDown:(e:ReactPointerEvent<HTMLElement>)=>start(e,name,click),
  // A pointer click is handled on release. Keep keyboard and AT activation.
  onClick:(e:ReactMouseEvent<HTMLElement>)=>{if(e.detail===0)click()}
 })
}
