import {useEffect,useLayoutEffect,useMemo,useRef,useState} from "react"
import {ArrowDown,ArrowUp,Plus,RotateCcw,SquarePen,Trash2} from "lucide-react"
import {Modal} from "./Chrome"
import {suggestions} from "./Control"
import {distinct,type QuickCondition,type UI} from "./data"
import "./QuickConditions.css"

function automatic(pref:UI){
 return distinct([...pref.aliases,...suggestions].map(a=>a.name)).slice(0,5).map(name=>{
  const field=/[\s:"|()：｜（）]|^[-－]/.test(name)?'"'+name.replaceAll('"','\\"')+'"':name
  return {name,query:field+":"}
 })
}

function append(input:string,condition:string,items:QuickCondition[]){
 // Let a second shortcut replace a still-empty field inserted by the first.
 let before=input.trim()
 const prefix=/[:：][=＝]?$/
 for(const item of items){
  if(prefix.test(item.query)&&(before===item.query||before.endsWith(" "+item.query))){
   before=before.slice(0,-item.query.length).trimEnd()
   break
  }
 }
 if(!before)return condition
 // An OR within a complete shortcut must remain grouped with this shortcut.
 const group=(q:string)=>!prefix.test(q)&&/[\|｜]|\bOR\b/.test(q)?"("+q+")":q
 return group(before)+" "+group(condition)
}

type Choose={pref:UI;input:string;edit:(i:number)=>void;apply:(query:string)=>void}
export function QuickBar({pref,input,edit,apply}:Choose){
 const items=useMemo(()=>pref.quickConditions??automatic(pref),[pref.quickConditions,pref.aliases])
 const container=useRef<HTMLDivElement>(null),list=useRef<HTMLDivElement>(null)
 const [visible,count]=useState(items.length)
 useLayoutEffect(()=>{
  const bar=container.current!,buttons=list.current!
  function resize(){
   const widths=Array.from(buttons.children,el=>el.getBoundingClientRect().width+2)
   const room=bar.clientWidth-(widths.reduce((a,b)=>a+b,0)-2>bar.clientWidth?68:0)
   let total=0
   const index=widths.findIndex(w=>(total+=w)-2>room)
   count(index<0?widths.length:index)
  }
  resize()
  const observer=new ResizeObserver(resize)
  observer.observe(bar)
  return ()=>observer.disconnect()
 },[items])
 function pick(i:number){apply(append(input,items[i].query,items))}
 return <>
  <button className="bare qc-edit" aria-label="编辑快捷条件" title="编辑快捷条件" onClick={()=>edit(0)}><SquarePen/>快捷条件</button>
  <div className="line qc-bar grow" ref={container}>
   <div className="line quickList grow" ref={list}>
    {items.map(({name,query},i)=><button key={i} className="bare" style={{visibility:i<visible?"visible":"hidden"}}
     title={query+"　·　右键编辑"} onContextMenu={e=>{e.preventDefault();edit(i)}} onClick={()=>pick(i)}>
     <span className="clip">{name}</span></button>)}
   </div>
   {visible<items.length&&<select title="全部快捷条件" aria-label="全部快捷条件" value="" onChange={e=>pick(+e.target.value)}>
    <option value="" disabled>更多</option>
    {items.map((item,i)=><option key={i} value={i}>{item.name}　·　{item.query}</option>)}
   </select>}
  </div>
 </>
}

type Edit={pref:UI;index:number;input:string;close:()=>void;save:(items:QuickCondition[]|null)=>Promise<void>}
export function QuickEditor({pref,input,index,close,save}:Edit){
 const [draft,set]=useState(()=>pref.quickConditions??automatic(pref))
 const [auto,reset]=useState(pref.quickConditions==null)
 const [busy,wait]=useState(false),[error,fail]=useState("")
 const list=useRef<HTMLDivElement>(null)
 function focus(i:number){
  const field=list.current?.querySelectorAll<HTMLInputElement>(".qc-row input:first-child")[i]
  field?.focus();field?.select()
 }
 useEffect(()=>focus(index),[index])
 function change(next:QuickCondition[]){
  fail("");reset(false);set(next)
 }
 function add(query=""){
  change([...draft,{name:"",query}])
  requestAnimationFrame(()=>focus(draft.length))
 }
 function move(i:number,step:number){
  const next=[...draft]
  next.splice(i+step,0,...next.splice(i,1))
  change(next)
  requestAnimationFrame(()=>focus(i+step))
 }
 async function submit(){
  if(busy)return
  wait(true);fail("")
  try{
   await save(auto?null:draft.map(({name,query})=>({name:name.trim(),query:query.trim()})))
   close()
  }catch(e){
   fail(String(e))
   const match=/第 (\d+) 行/.exec(String(e))
   if(match)requestAnimationFrame(()=>focus(+match[1]-1))
  }finally{wait(false)}
 }
 return <Modal title="编辑快捷条件" close={()=>{if(!busy)close()}} wide>
  <div className="qc-dialog">
   <p>点击快捷条件会追加到搜索框。填 <code>客户:</code> 可留待输入客户名，填 <code>分区:=北区</code> 可直接查北区。</p>
   <fieldset disabled={busy}>
    <div className="qc-label"><strong>按钮名称</strong><strong>搜索内容</strong><small>调整顺序</small></div>
    <div className="qc-list" ref={list}>
     {draft.map(({name,query},i)=><div className="qc-row" key={i}>
      <input className="txt" aria-label={"名称 "+(i+1)} value={name} placeholder="如 北区"
       onChange={e=>change(draft.map((item,j)=>i===j?{...item,name:e.target.value}:item))}/>
      <input className="txt" aria-label={"搜索内容 "+(i+1)} value={query} placeholder="如 分区:=北区"
       onChange={e=>change(draft.map((item,j)=>i===j?{...item,query:e.target.value}:item))}/>
      <div className="line">
       <button className="icon" title="上移" aria-label={"上移 "+(i+1)} disabled={!i} onClick={()=>move(i,-1)}><ArrowUp/></button>
       <button className="icon" title="下移" aria-label={"下移 "+(i+1)} disabled={i===draft.length-1} onClick={()=>move(i,1)}><ArrowDown/></button>
       <button className="icon" title="移除" aria-label={"移除 "+(i+1)} onClick={()=>change(draft.filter((_,j)=>j!==i))}><Trash2/></button>
      </div>
     </div>)}
     {!draft.length&&<p>未设置快捷条件。保存后可随时添加，或恢复自动推荐。</p>}
    </div>
    <div className="line qc-actions">
     <button onClick={()=>add()}><Plus/>添加条件</button>
     <button onClick={()=>add(input.trim())} disabled={!input.trim()} title={input.trim()||"请先在主搜索框中填写条件"}>添加当前搜索</button>
     <div className="grow"/>
     <button className="bare" disabled={auto} onClick={()=>{set(automatic(pref));reset(true);fail("")}}><RotateCcw/>恢复自动推荐</button>
    </div>
   </fieldset>
   {error&&<p className="error" role="alert">{error}</p>}
   <div className="buttons">
    <small className="grow">{auto?"自动推荐会跟随本库的字段别名变化。":"自定义条件仅保存到当前资料库，字段别名保持不变。"}</small>
    <button disabled={busy} onClick={close}>取消</button>
    <button className="primary" disabled={busy} onClick={submit}>{busy?"保存中…":"保存修改"}</button>
   </div>
  </div>
 </Modal>
}
