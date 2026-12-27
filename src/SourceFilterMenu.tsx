import {useEffect,useLayoutEffect,useMemo,useRef,useState} from "react"
import {nextScreenId} from "./screenId"
import {Search,X} from "lucide-react"
import {engine,num,type SourceFilter} from "./data"

type Option=SourceFilter["values"][number]
type Choices={items:(Option&{count:number})[];hasMore:boolean}
type Props={
  column:string;anchor:DOMRect;scope:object;current?:SourceFilter
  apply:(rule:SourceFilter)=>void;close:()=>void
}
const display=(v:Option)=>v.label||"（空白）"
export const filterLabel=(rule:SourceFilter)=>rule.column+" = "+rule.values.map(display).join("、")

export function SourceFilterMenu({column,anchor,scope,current,apply,close}:Props){
  const dialog=useRef<HTMLDialogElement>(null)
  const [search,text]=useState("")
  const [composing,ime]=useState(false)
  const [attempt,retry]=useState(0)
  const [selected,pick]=useState(()=>new Map(current?.values.map(v=>[v.key,v])))
  const request=useMemo(()=>({...scope,column,searchValue:search}),[scope,column,search,attempt])
  const [response,receive]=useState<{request:typeof request;choices?:Choices;error?:string}>()
  const {choices,error}=response?.request===request&&!composing?response:{}
  useLayoutEffect(()=>{
    const el=dialog.current!
    el.showModal()
    function place(){
      el.style.left=Math.max(8,Math.min(anchor.left,innerWidth-el.offsetWidth-8))+"px"
      el.style.top=Math.max(8,Math.min(anchor.bottom+4,innerHeight-el.offsetHeight-8))+"px"
    }
    place()
    const observer=new ResizeObserver(place)
    observer.observe(el)
    window.addEventListener("resize",place)
    el.querySelector("input")?.focus()
    return ()=>{observer.disconnect();window.removeEventListener("resize",place);el.close()}
  },[anchor])
  useEffect(()=>{
    if(composing)return
    let live=true,pending=false
    const screenId=nextScreenId()
    const timer=setTimeout(()=>{
      pending=true
      engine<Choices>("lookup_values",{...request,screenId}).then(choices=>{
        if(live)receive({request,choices})
      }).catch(e=>{if(live)receive({request,error:String(e)})}).finally(()=>{pending=false})
    },search?160:0)
    return ()=>{live=false;clearTimeout(timer);if(pending)void engine("cancel_screen",{screenId}).catch(()=>{})}
  },[request,composing])
  function toggle(values:Option[],checked:boolean){
    pick(old=>{
      const updated=new Map(old)
      for(const {key,label} of values){
        if(checked)updated.set(key,{key,label})
        else updated.delete(key)
      }
      return updated
    })
  }
  const items=choices?.items??[]
  const hidden=[...selected.values()].filter(v=>!items.some(o=>o.key===v.key))
  return <dialog ref={dialog} className="ls-menu" aria-label={"筛选主表 · "+column} onCancel={close}
    onClick={e=>{if(e.target===e.currentTarget)close()}}>
    <section>
      <div className="line"><strong className="clip grow" title={column}>{column}</strong>
        <small>已选 {selected.size} 项</small>
        <button aria-label="关闭列筛选" className="icon" onClick={close}><X/></button></div>
      <div className="line ls-filter"><Search/>
        <input className="grow" aria-label="搜索列值" placeholder="搜索列值" value={search}
          onCompositionStart={()=>ime(true)} onCompositionEnd={()=>ime(false)} onChange={e=>text(e.target.value)}/>
        {search&&<button className="icon" aria-label="清除列值搜索" onClick={()=>text("")}><X/></button>}
      </div>
      <div className="line ls-bulk"><button className="bare" disabled={!items.length} onClick={()=>toggle(items,true)}>全选列表</button>
        <button className="bare" disabled={!selected.size} onClick={()=>pick(new Map())}>清空勾选</button>
        <div className="grow"/><small>行数</small></div>
      <div className="ls-choices">
        {error?<div role="alert" className="center">{error}<button onClick={()=>retry(n=>n+1)}>重试</button></div>
          :!choices?<div className="center">正在读取列值…</div>
          :<>
            {!items.length&&<div className="center">没有匹配的列值</div>}
            {items.map(v=><label key={v.key}>
              <input type="checkbox" aria-label={display(v)} checked={selected.has(v.key)} onChange={e=>toggle([v],e.target.checked)}/>
              <span className="clip grow" title={display(v)}>{display(v)}</span><small>{num(v.count)}</small>
            </label>)}
            {choices.hasMore&&<small>仅列出 300 项，可输入关键词缩小范围。</small>}
            {!!hidden.length&&<><small>下列已选值不在当前列表中</small>{hidden.map(v=><label key={v.key}>
              <input type="checkbox" checked onChange={()=>toggle([v],false)}/><span className="clip">{display(v)}</span></label>)}</>}
          </>}
      </div>
      <div className="line ls-done">
        <button className="bare" disabled={!current} onClick={()=>apply({column,values:[]})}>清除本列</button>
        <div className="grow"/><button onClick={close}>取消</button>
        <button className="primary" disabled={!selected.size} onClick={()=>apply({column,values:[...selected.values()]})}>应用筛选</button>
      </div>
    </section>
  </dialog>
}
