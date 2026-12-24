import {useEffect,useRef,useState} from "react"
import {useVirtualizer} from "@tanstack/react-virtual"
import {ArrowLeftToLine,ArrowDown,ArrowUp,GripVertical,Search} from "lucide-react"
import {Modal} from "./Chrome"
import {visible,schema,num,type Group,type Hit,type UI,type Patch} from "./data"

// The transient "ignore empty" filter must never become a saved projection.
export function moveColumn(list:string[],name:string,to:number){
 const next=list.filter(c=>c!==name)
 next.splice(to,0,name)
 return next
}

export function ColumnsDialog({first,close,pref,patch,group,ignoreEmpty,onApply}:{
 first:Hit;close:()=>void;pref:UI;patch:Patch;group?:Group;ignoreEmpty?:boolean;onApply?:()=>void
}){
 const key=schema(first)
 const [order,set]=useState(()=>visible(first,pref.columns))
 const [needle,search]=useState("")
 const list=useRef<HTMLDivElement>(null)
 const position=new Map(order.map((name,i)=>[name,i]))
 const empty=new Set(group?.empty)
 const term=needle.trim().toLowerCase()
 const sorted=[...order,...first.headers.filter(h=>!position.has(h))]
 const matches=term?sorted.filter(h=>h.toLowerCase().includes(term)):sorted
 const virtual=useVirtualizer({count:matches.length,getScrollElement:()=>list.current,estimateSize:()=>36,overscan:5})
 useEffect(()=>{if(list.current)list.current.scrollTop=0},[needle])
 function apply(){
  patch({columns:{...pref.columns,[key]:{...pref.columns[key],order}}})
  onApply?.()
  close()
 }
 function move(name:string,to:number){
  set(moveColumn(order,name,to))
  if(!term)virtual.scrollToIndex(to,{align:"auto"})
 }
 return <Modal title="显示列与列序" close={close}>
  <p>可拖动调整顺序。同表头分组、复制和导出共用列设置。</p>
  <div className="line rc-search"><Search/>
   <input className="grow" aria-label="搜索结果列" placeholder="搜索列名" value={needle} onChange={e=>search(e.target.value)}/>
   <small>勾选 {num(order.length)} / {num(first.headers.length)} 列</small>
  </div>
  <div className="line rc-bulk">
   <button className="bare" onClick={()=>set(first.headers)}>恢复默认列</button>
   {!!group&&<button className="bare" disabled={!empty.size} title="将本组全空列从同表头分组的显示列设置中移除" onClick={()=>set(order.filter(h=>!empty.has(h)))}>隐藏全组空列</button>}
  </div>
  <div className="rc-list" ref={list}>
   {!matches.length&&<p className="center">未找到匹配的列</p>}
   <div style={{height:virtual.getTotalSize(),position:"relative"}}>
    {virtual.getVirtualItems().map(v=>{
     const h=matches[v.index],i=position.get(h)
     return <div className="line prefrow" key={h} style={{top:v.start}} draggable
      onDragStart={e=>e.dataTransfer.setData("text/eqs-col",h)} onDragOver={e=>e.preventDefault()} onDrop={e=>{
       e.preventDefault()
       const from=e.dataTransfer.getData("text/eqs-col")
       if(first.headers.includes(from)&&from!==h)move(from,i??order.length)
      }}>
      <GripVertical/>
      <label className="grow"><input type="checkbox" checked={i!==undefined} onChange={e=>set(e.target.checked?[...order,h]:order.filter(c=>c!==h))}/>
       <span className="clip" title={h}>{h}</span></label>
      <small>{i===undefined?"隐藏":ignoreEmpty&&empty.has(h)?"本次空列":i+1}</small>
      <button className="icon" title={"前移 "+h} disabled={!i} onClick={()=>move(h,i!-1)}><ArrowUp/></button>
      <button className="icon" title={"后移 "+h} disabled={i===undefined||i===order.length-1} onClick={()=>move(h,i!+1)}><ArrowDown/></button>
      <button className="bare" aria-label={"置前 "+h} title={"移至首列 "+h} disabled={i===0} onClick={()=>move(h,0)}><ArrowLeftToLine/>置前</button>
     </div>
    })}
   </div>
  </div>
  <div className="buttons"><button onClick={close}>取消</button><button className="primary" disabled={!order.length} onClick={apply}>应用列设置</button></div>
 </Modal>
}
