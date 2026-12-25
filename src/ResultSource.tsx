import {useEffect,useState,type ReactNode} from "react"
import {createPortal} from "react-dom"
import {sheetLabel,splitOrdinal,isSplitSource,type Hit} from "./data"

export type Origin=Pick<Hit,"path"|"file"|"sheet"|"block">
export function SourceHint({item,children}:{item:Origin;children:ReactNode}){
 const [anchor,show]=useState<{x:number;y:number}>()
 useEffect(()=>{
  if(!anchor)return
  const hide=()=>show(undefined)
  window.addEventListener("scroll",hide,true)
  window.addEventListener("resize",hide)
  return ()=>{window.removeEventListener("scroll",hide,true);window.removeEventListener("resize",hide)}
 },[anchor])
 const {path,file}=item
 const caption=sheetLabel(item)
 const note=isSplitSource(item)?splitOrdinal:""
 const title=[path||file,caption,note].filter(Boolean).join("\n")
 return <span className="clip result-source" aria-label={title} title={!anchor?title:undefined}
  onMouseEnter={e=>show({x:Math.min(window.innerWidth-412,e.clientX+10),y:e.clientY})}
  onMouseLeave={()=>show(undefined)}>
  {children}
  {anchor&&createPortal(<div className="result-tip" role="tooltip"
   style={{left:Math.max(8,anchor.x),...(anchor.y>window.innerHeight/2?{bottom:window.innerHeight-anchor.y+14}:{top:anchor.y+14})}}>
   <strong>{caption}</strong><div>{path||file}</div>{note&&<div>{note}</div>}
  </div>,document.body)}
 </span>
}
