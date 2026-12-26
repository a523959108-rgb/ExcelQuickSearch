import {useLayoutEffect,useRef,useState} from "react"
import {ArrowRight,Plus,X} from "lucide-react"
import {Modal} from "./Chrome"
import {changeSource,checkProblem,outcome,type FieldCheck} from "./alignmentFields"
import type {Report} from "./alignSession"
import {num,rowLabel,type Source} from "./data"

const empty=():FieldCheck=>({source:"",target:""})

export function AlignmentChecks({source,target,checks,apply,close}:{
 source:Source;target:Source;checks:FieldCheck[];apply:(v:FieldCheck[])=>void;close:()=>void
}){
 const [rows,edit]=useState<FieldCheck[]>(()=>checks.length?checks:[empty()])
 const list=useRef<HTMLDivElement>(null),add=useRef<HTMLButtonElement>(null)
 const pendingFocus=useRef<number|null>(null)
 useLayoutEffect(()=>{
  if(pendingFocus.current===null)return
  const index=Math.min(pendingFocus.current,rows.length-1)
  const field=list.current?.children[index]?.querySelector("select")
  pendingFocus.current=null
  if(field)field.focus()
  else add.current?.focus()
 },[rows])
 const update=(i:number,pair:FieldCheck)=>edit(rows.map((row,n)=>n===i?pair:row))
 const problem=checkProblem(rows)
 return <Modal title="核对字段" wide close={close}>
  <div className="al-config">
   <p>主键匹配后，逐条核对以下字段。任意一组不同或只有一边为空，就记为有差异。</p>
   <div className="al-pair"><b>主表字段</b><span/><b>目标表字段</b></div>
   <div className="al-pairs" ref={list}>
    {rows.map((pair,i)=><div className="al-pair" key={i}>
     <select data-initial-focus={i===0?"":undefined} aria-label={"第 "+(i+1)+" 组主表核对字段"} value={pair.source}
      onChange={e=>update(i,changeSource(pair,e.target.value,target.headers))}>
      <option value="">选择字段</option>{source.headers.map(name=><option key={name} value={name}>{name}</option>)}
     </select>
     <ArrowRight aria-hidden="true"/>
     <select aria-label={"第 "+(i+1)+" 组目标表核对字段"} value={pair.target}
      onChange={e=>update(i,{...pair,target:e.target.value})}>
      <option value="">选择对应字段</option>{target.headers.map(name=><option key={name} value={name}>{name}</option>)}
     </select>
     <button type="button" className="icon" aria-label={"删除第 "+(i+1)+" 组核对字段"}
      onClick={()=>{pendingFocus.current=i;edit(rows.filter((_,n)=>i!==n))}}><X/></button>
    </div>)}
   </div>
   <div className="line">
    <button type="button" ref={add} onClick={()=>{pendingFocus.current=rows.length;edit([...rows,empty()])}}><Plus/>添加一组</button>
    <small role="status">{problem}</small>
   </div>
   <p>按文本核对，只忽略首尾空白。001 和 1、100 和 100.00 视为不同。双方全空单独统计。选中的核对列始终显示。</p>
   <div className="buttons">
    {checks.length>0&&<button type="button" className="bare" onClick={()=>apply([])}>仅按主键比对</button>}
    <div className="grow"/>
    <button type="button" onClick={close}>取消</button>
    <button type="button" className="primary" disabled={!!problem||!rows.length&&!checks.length}
     onClick={()=>apply(rows)}>{rows.length?"应用 "+num(rows.length)+" 组":"清除核对字段"}</button>
   </div>
  </div>
 </Modal>
}

export function AlignmentDetails({pair,checks,source,target,close}:{
 pair:Report["items"][number];checks:FieldCheck[];source:Source;target:Source;close:()=>void
}){
 const cell=(side:Source,field:string,values:string[])=>{
  const value=values[side.headers.indexOf(field)]??""
  return <div><small>{field}</small>{value.trim()?<span>{value}</span>:<em>空</em>}</div>
 }
 return <Modal title="核对明细" wide close={close}>
  <div className="al-inspect">
   <p>主表{rowLabel(source)} {pair.sourceRow} → 目标{rowLabel(target)} {pair.targetRow}　·　第 {pair.ordinal} / {pair.count} 条匹配</p>
   {checks.map(({source:left,target:right},i)=>{
    const different=pair.changed?.includes(i)
    const blank=!pair.left[source.headers.indexOf(left)]?.trim()&&!pair.right[target.headers.indexOf(right)]?.trim()
    return <div key={i} className={"al-compare"+(different?" al-difference":"")}>
     {cell(source,left,pair.left)}
     <b>{different?outcome.different:blank?"双方空":outcome.same}</b>
     {cell(target,right,pair.right)}
    </div>
   })}
   <div className="buttons"><button type="button" data-initial-focus="" onClick={close}>关闭明细</button></div>
  </div>
 </Modal>
}
