import {useEffect,useRef,type MouseEvent} from "react"
import {copyText} from "./data"

// Wait briefly for a possible double click. Any second gesture (including
// Ctrl+C) takes precedence. Do not keep a clipboard task for a previous query.
export function useResultClick(queryId:string|undefined,notify:(s:string)=>void,problem:(s:string)=>void){
 const pending=useRef<()=>void>()
 const moved=useRef(false)
 useEffect(()=>()=>pending.current?.(),[queryId])
 function click(e:MouseEvent,value:string){
  if(e.button!==0||e.detail>1||e.ctrlKey||e.shiftKey||e.metaKey||e.altKey||moved.current||!value.trim())return
  pending.current?.()
  const interrupt=(e:KeyboardEvent)=>{
   if(e.key==="Escape"||((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==="c"))cancel()
  }
  const cancel=()=>{
   window.clearTimeout(timer)
   window.removeEventListener("pointerdown",cancel,true)
   window.removeEventListener("keydown",interrupt,true)
   pending.current=undefined
  }
  const timer=window.setTimeout(()=>{
   cancel()
   void copyText(value).then(()=>notify("已复制 1 格 · 不含表头")).catch(e=>problem(String(e)))
  },260)
  pending.current=cancel
  window.addEventListener("pointerdown",cancel,true)
  window.addEventListener("keydown",interrupt,true)
 }
 return {click,moved}
}
