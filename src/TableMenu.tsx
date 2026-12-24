import {useEffect,useLayoutEffect,useRef,useState,type MouseEvent} from "react"
import {createPortal} from "react-dom"
import type {LucideIcon} from "lucide-react"
import "./TableMenu.css"

export type Action={label:string;icon:LucideIcon;run:()=>void;disabled?:boolean}
type Menu={title:string;sections:Action[][];x:number;y:number;origin:HTMLElement}

// Only the active menu owns global listeners. Cancel it if the data is replaced.
export function useTableMenu(scope:unknown){
 const [menu,set]=useState<Menu>()
 useEffect(()=>set(undefined),[scope])
 function open(event:MouseEvent,title:string,...sections:Action[][]){
  event.preventDefault()
  event.stopPropagation()
  const origin=event.target as HTMLElement
  const rect=origin.getBoundingClientRect()
  const keyboard=!event.clientX&&!event.clientY
  set({title,sections:sections.filter(s=>s.length),origin,
   x:keyboard?rect.left:event.clientX,y:keyboard?rect.bottom:event.clientY})
 }
 return {open,view:menu&&<MenuView menu={menu} close={()=>set(undefined)}/>}
}

function MenuView({menu,close}:{menu:Menu;close:()=>void}){
 const ref=useRef<HTMLDivElement>(null)
 useLayoutEffect(()=>{
  const node=ref.current!
  node.style.left=Math.max(6,Math.min(menu.x,innerWidth-node.offsetWidth-6))+"px"
  node.style.top=Math.max(6,Math.min(menu.y,innerHeight-node.offsetHeight-6))+"px"
  node.querySelector("button:enabled")?.scrollIntoView({block:"nearest"})
  node.querySelector<HTMLButtonElement>("button:enabled")?.focus({preventScroll:true})
 },[menu])
 useEffect(()=>{
  const outside=(e:Event)=>{if(!ref.current?.contains(e.target as Node))close()}
  window.addEventListener("pointerdown",outside,true)
  // A programmatic reveal just before contextmenu can deliver its scroll
  // event on the next frame. Only later scrolling should close this menu.
  const frame=requestAnimationFrame(()=>window.addEventListener("scroll",outside,true))
  window.addEventListener("blur",close)
  window.addEventListener("resize",close)
  return ()=>{
   window.removeEventListener("pointerdown",outside,true)
   cancelAnimationFrame(frame)
   window.removeEventListener("scroll",outside,true)
   window.removeEventListener("blur",close)
   window.removeEventListener("resize",close)
  }
 },[close])
 return createPortal(<div className="table-menu" ref={ref} role="menu" aria-label={menu.title}
  onContextMenu={e=>e.preventDefault()} onKeyDown={e=>{
   const {key}=e
   if(key==="Escape"||key==="Tab"){
    e.preventDefault();e.stopPropagation();close()
    menu.origin.closest<HTMLElement>("button,[tabindex]")?.focus({preventScroll:true})
    return
   }
   if(!["ArrowUp","ArrowDown","Home","End"].includes(key))return
   e.preventDefault();e.stopPropagation()
   const buttons=Array.from(ref.current!.querySelectorAll<HTMLButtonElement>("button:enabled"))
   const i=buttons.indexOf(document.activeElement as HTMLButtonElement)
   buttons[key==="Home"?0:key==="End"?buttons.length-1:(i+(key==="ArrowDown"?1:-1)+buttons.length)%buttons.length]?.focus()
  }}>
  <div className="clip" title={menu.title}>{menu.title}</div>
  {menu.sections.map((section,i)=><div role="group" key={i}>
   {section.map(({icon:Icon,label,disabled,run})=><button type="button" key={label} role="menuitem" tabIndex={-1}
    disabled={disabled} onClick={()=>{close();run()}}><Icon/>{label}</button>)}
  </div>)}
 </div>,menu.origin.closest("dialog[open]")??document.body)
}
