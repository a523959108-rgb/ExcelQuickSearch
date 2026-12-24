import {useCallback,useLayoutEffect,useMemo,useRef,useState,type PointerEvent as ReactPointerEvent} from "react"
import "./ColumnSizer.css"

const min=80,max=1800
const clamp=(w:number)=>Math.max(min,Math.min(max,Math.round(w)))

// Measure just the loaded page on request. Never scan the database on resize.
export function fitWidth(name:string,values:string[],padding=92){
 const ctx=document.createElement("canvas").getContext("2d")
 const family=getComputedStyle(document.body).fontFamily
 if(ctx)ctx.font="600 13px "+family
 const measure=(s:string)=>ctx?.measureText(s).width??s.length*13
 let best=measure(name)+padding
 if(ctx)ctx.font="14px "+family
 for(const value of values){
  if(!value)continue
  if(value.length>512)return max
  best=Math.max(best,measure(value.replace(/[\n\r\t]/g," "))+32)
  if(best>=max)return max
 }
 return clamp(Math.ceil(best))
}

// Auxiliary grids can include unlocked, memory-only workbooks. Keep only a
// layout identifier, column ordinals and pixel widths in WebView storage.
type Sizes=Record<number,number>
function layoutKey(scope:string,headers:string[]){
 const s=JSON.stringify([scope,headers])
 let h=2166136261
 for(let i=0;i<s.length;i++)h=Math.imul(h^s.charCodeAt(i),16777619)
 return "eqs-width-v1-"+(h>>>0).toString(36)
}
function loadSizes(key:string):Sizes{
 try{
  const raw=JSON.parse(localStorage.getItem(key)??"{}")
  return Object.fromEntries(Object.entries(raw).filter(([,w])=>typeof w==="number"&&w>=min&&w<=max)) as Sizes
 }catch{return {}}
}
export function useColumnWidths(scope:string,headers:string[]){
 const key=useMemo(()=>layoutKey(scope,headers),[scope,headers])
 const [saved,set]=useState(()=>({key,widths:loadSizes(key)}))
 if(saved.key!==key)set({key,widths:loadSizes(key)})
 const widths=useMemo(()=>Object.fromEntries(Object.entries(saved.widths).map(([i,w])=>[headers[Number(i)],w])),[headers,saved])
 const dirty=useRef<{key:string;widths:Sizes}>()
 const flush=useCallback(()=>{
  const write=dirty.current
  if(!write)return
  dirty.current=undefined
  try{
   if(Object.keys(write.widths).length)localStorage.setItem(write.key,JSON.stringify(write.widths))
   else localStorage.removeItem(write.key)
  }catch{/* Retain in-session widths when storage is unavailable. */}
 },[])
 useLayoutEffect(()=>{
  window.addEventListener("pagehide",flush)
  return ()=>{window.removeEventListener("pagehide",flush);flush()}
 },[key,flush])
 useLayoutEffect(()=>{
  if(!dirty.current)return
  const timer=setTimeout(flush,160)
  return ()=>clearTimeout(timer)
 },[saved,flush])
 const reset=useCallback(()=>{set(dirty.current={key,widths:{}})},[key])
 function change(name:string,width?:number){
  const i=headers.indexOf(name)
  if(i<0)return
  const next={...saved.widths}
  if(width===undefined)delete next[i]
  else next[i]=clamp(width)
  set(dirty.current={key,widths:next})
 }
 return [widths,change,reset] as const
}

type Props={
 name:string;width?:number;onFit:()=>void;onChange:(width:number)=>void
 onPreview:(width?:number)=>void
}

export function ColumnSizer({name,width,onFit,onChange,onPreview}:Props){
 const stop=useRef<()=>void>()
 useLayoutEffect(()=>()=>stop.current?.(),[name])
 function start(e:ReactPointerEvent<HTMLElement>){
  if(!e.isPrimary||e.button!==0)return
  e.stopPropagation()
  e.preventDefault()
  const el:HTMLElement=e.currentTarget
  const w=el.parentElement!.getBoundingClientRect().width
  const {pointerId:id,clientX:x}=e
  const controller=new AbortController()
  const {signal}=controller
  let frame=0,next=w,changed=false
  el.setPointerCapture(id)
  el.classList.add("sizing")
  function finish(cancel=false){
   controller.abort()
   stop.current=undefined
   cancelAnimationFrame(frame)
   el.classList.remove("sizing")
   if(el.hasPointerCapture(id))el.releasePointerCapture(id)
   if(!changed)return
   onPreview(undefined)
   if(!cancel)onChange(next)
  }
  function move(ev:PointerEvent){
   if(ev.pointerId!==id||(!changed&&Math.abs(ev.clientX-x)<2))return
   changed=true
   next=clamp(w+ev.clientX-x)
   if(!frame)frame=requestAnimationFrame(()=>{
    frame=0
    onPreview(next)
   })
  }
  const cancel=()=>finish(true)
  stop.current=cancel
  el.addEventListener("pointermove",move,{signal})
  el.addEventListener("pointerup",ev=>{if(ev.pointerId===id){move(ev);finish()}},{signal})
  el.addEventListener("lostpointercapture",cancel,{signal})
  el.addEventListener("pointercancel",cancel,{signal})
  window.addEventListener("blur",cancel,{signal})
  window.addEventListener("keydown",ev=>{if(ev.key==="Escape"){ev.preventDefault();ev.stopPropagation();cancel()}},{signal,capture:true})
 }
 return <i className="resizer" role="separator" aria-orientation="vertical" aria-label={"调整列宽 "+name}
  aria-valuemin={min} aria-valuemax={max} aria-valuenow={width} tabIndex={0}
  title="拖动调整列宽 · 双击适应本页内容 · 方向键微调"
  onPointerDown={start} onClick={e=>e.stopPropagation()}
  onDoubleClick={e=>{e.preventDefault();e.stopPropagation();onFit()}}
  onKeyDown={e=>{
   if(!["ArrowLeft","ArrowRight","Enter"].includes(e.key))return
   e.preventDefault();e.stopPropagation()
   if(e.key==="Enter")onFit()
   else onChange(clamp(e.currentTarget.parentElement!.getBoundingClientRect().width+(e.key==="ArrowLeft"?-1:1)*(e.shiftKey?40:8)))
  }}/>
}
