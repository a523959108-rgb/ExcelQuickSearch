import {useEffect,useState} from "react"
import {createPortal} from "react-dom"
import {invoke} from "@tauri-apps/api/core"
import {Cpu,ScanSearch} from "lucide-react"
import {Modal} from "./Chrome"
import {engine,type LinkedCell} from "./data"
import "./FieldAdvice.css"

type Props={column:string;names:string[];cell?:LinkedCell;onPick:(name:string)=>void}
type Result={
 device:"CPU"|"NPU";reason:string;elapsedMs:number;maxError?:number
 items:{name:string;score:number;why:string}[]
}

export function FieldAdvice(props:Props){
 const [open,setOpen]=useState(false)
 return <>
  <button type="button" disabled={!props.column||!props.names.length} onClick={()=>setOpen(true)}><ScanSearch/>推荐对应列</button>
  {open&&createPortal(
   <div onKeyDown={e=>{
    // Escape dismisses this layer only, preserving the caller's draft.
    if(e.key==="Escape"){e.preventDefault();e.stopPropagation();setOpen(false)}
   }}>
    <AdviceDialog key={JSON.stringify([props.column,props.names])} {...props} close={()=>setOpen(false)}/>
   </div>,document.body)}
 </>
}

function AdviceDialog({column,names,onPick,close,cell}:Props&{close:()=>void}){
 const [preview,show]=useState("")
 useEffect(()=>{
  if(!cell||cell.column!==column)return
  let active=true
  engine<{key:string;rule:string;targets:{name:string;rule:string}[]}>("linked_preview",{column,names,value:cell.value,targets:cell.targets,keyMode:cell.keyMode})
   .then(res=>{if(active)show("本次联查 · "+res.rule+"「"+res.key+"」 · "+(cell.matchMode==="exact"?"整格":"包含")+" → "+(res.targets.map(t=>t.name+"（"+t.rule+"）").join("、")||"没有自动对应列"))})
   .catch(()=>{if(active)show("无法预览当前联查值")})
  return ()=>{active=false}
 },[column,names,cell])
 const [result,setResult]=useState<Result>()
 const [error,setError]=useState("")
 const [attempt,retry]=useState(0)
 const [busy,setBusy]=useState(true)
 useEffect(()=>{
  let active=true
  setBusy(true)
  setError("")
  void invoke<Result>("field_advice",{column,names,npu:attempt>0})
   .then(res=>{if(active)setResult(res)})
   .catch(e=>{if(active)setError(String(e))})
   .finally(()=>{if(active)setBusy(false)})
  return ()=>{active=false}
  // Parent keys this dialog by the complete set of headers.
 },[attempt])
 return <Modal title="推荐对应列" close={close}>
  <div className="field-advice">
   <div className="line"><small>主表列</small><strong className="clip" title={column}>{column}</strong></div>
   <p>只推荐表头，不读取单元格。评分用于排序，请核对实际取值和匹配规则后再比对。</p>
   {preview&&<small className="clip accent" title={preview}>{preview}</small>}
   <div role="status" aria-live="polite">
    {busy?(attempt?"正在试算 Intel NPU 并核对 CPU 结果，最多等待 20 秒…":"正在比较表头…"):result&&<>
     <strong>{result.device==="NPU"?"Intel NPU":"CPU"}</strong> · {result.elapsedMs||"< 1"} ms
     {result.maxError!=null&&<> · 最大分差 {(result.maxError*100).toFixed(2)} 分</>}
     {result.reason&&<p>{result.reason}</p>}
    </>}
   </div>
   {error&&<div role="alert" className="error">{error}</div>}
   {result&&!result.items.length&&<p>未找到合适的候选列，关闭后可手动指定。</p>}
   {result?.items.map(({name,score,why})=>
    <button type="button" className="field-option" key={name} disabled={busy} onClick={()=>{onPick(name);close()}}>
     <span className="grow"><strong className="clip" title={name}>{name}</strong><small>{why}</small></span>
     <small>{Math.round(score*100)} 分</small><strong className="accent">选用</strong>
    </button>)}
   <div className="line">
    <button type="button" disabled={busy} onClick={()=>retry(x=>x+1)}><Cpu/>用 Intel NPU 试算</button>
    <small>不可用时自动使用 CPU</small>
   </div>
  </div>
 </Modal>
}
