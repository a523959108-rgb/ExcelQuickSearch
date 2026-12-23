import {useEffect,useMemo,useRef,useState} from "react"
import {useVirtualizer} from "@tanstack/react-virtual"
import {ArrowLeft,ArrowRight,Columns3,Pin,PinOff,Search} from "lucide-react"
import {Modal} from "./Chrome"
import {distinct,num,type Source,type Patch,type UI} from "./data"
import "./MasterColumns.css"

type Settings={hidden:string[];frozen:string[]}
type Master=Pick<Source,"fileId"|"sheet"|"block"|"headers">
const none:string[]=[]

/** Keep the master independent of the right-hand projection. Store names, not
 * offsets, so inserting a column on a subsequent scan cannot hide the wrong one. */
export function useMasterColumns(source:Master,pref:UI,patch:Patch,preferredFields:string[]=none){
  const {fileId,sheet,block,headers}=source
  const key=JSON.stringify([fileId,sheet,block])
  const saved=pref.masterColumns?.[key]
  const layout=useMemo(()=>{
    const indexes=new Map(headers.map((name,i)=>[name,i]))
    const exists=(name:string)=>indexes.has(name)
    const priority=new Set(preferredFields.filter(exists))
    const fields=distinct([...priority,...headers])
    const hidden=new Set((saved?.hidden??none).filter(exists))
    // A changed schema may have removed every previously visible field.
    if(hidden.size===fields.length)hidden.clear()
    const frozen=new Set((saved?.frozen??none).filter(name=>exists(name)&&!hidden.has(name)))
    const columns=distinct([...frozen,...fields]).filter(name=>!hidden.has(name)).map(name=>({
      name,index:indexes.get(name)!,preferred:priority.has(name),frozen:frozen.has(name),
    }))
    return {key,columns,fields,hidden:[...hidden],frozen:[...frozen]}
  },[key,headers,preferredFields,saved])
  function apply(settings:Settings){
    const next={...pref.masterColumns}
    if(!settings.hidden.length&&!settings.frozen.length)delete next[key]
    else next[key]=settings
    patch({masterColumns:next})
  }
  return {...layout,apply}
}

export type MasterLayout=ReturnType<typeof useMasterColumns>

export function MasterColumnsButton({layout}:{layout:MasterLayout}){
  const [open,toggle]=useState(false)
  const info="隐藏 "+num(layout.hidden.length)+" 列，冻结 "+num(layout.frozen.length)+" 列"
  return <>
    <button className={"mc-toggle"+(layout.hidden.length||layout.frozen.length?" active":"")} type="button"
      title={"主表列设置 · "+info} aria-label="主表列设置" aria-haspopup="dialog" aria-expanded={open}
      onClick={()=>toggle(true)}><Columns3/>列设置</button>
    {open&&<MasterColumns key={layout.key} layout={layout} close={()=>toggle(false)}/>}
  </>
}

function MasterColumns({layout,close}:{layout:MasterLayout;close:()=>void}){
  const [hidden,hide]=useState(()=>new Set(layout.hidden))
  const [frozen,freeze]=useState(layout.frozen)
  const [needle,search]=useState("")
  const list=useRef<HTMLDivElement>(null)
  const fields=layout.fields
  const matches=useMemo(()=>{
    const term=needle.trim().toLowerCase()
    return term?fields.filter(name=>name.toLowerCase().includes(term)):fields
  },[needle,fields])
  const virtual=useVirtualizer({count:matches.length,getScrollElement:()=>list.current,estimateSize:()=>34,overscan:6})
  useEffect(()=>{if(list.current)list.current.scrollTop=0},[needle])
  const positions=new Map(frozen.map((name,i)=>[name,i]))
  function changeVisibility(names:string[],visible:boolean){
    const next=new Set(hidden)
    for(const name of names){
      if(visible)next.delete(name)
      else next.add(name)
    }
    hide(next)
    if(!visible)freeze(frozen.filter(name=>!next.has(name)))
  }
  function pin(name:string){
    if(positions.has(name))freeze(frozen.filter(c=>c!==name))
    else{
      changeVisibility([name],true)
      freeze([...frozen,name])
    }
  }
  function move(i:number,step:number){
    const next=[...frozen]
    next.splice(i+step,0,...next.splice(i,1))
    freeze(next)
  }
  const count=fields.length-hidden.size
  return <Modal title="主表列设置" close={close}>
    <div className="mc-pane">
      <div className="line mc-search"><Search/>
        <input className="grow" aria-label="搜索主表列" placeholder="搜索列名" value={needle} onChange={e=>search(e.target.value)}/>
        <small>显示 {num(count)} / {num(fields.length)} 列</small>
      </div>
      <div className="line mc-bulk">
        <button className="bare" disabled={!matches.length} onClick={()=>changeVisibility(matches,true)}>{needle?"显示匹配列":"全部显示"}</button>
        <button className="bare" disabled={!matches.length} onClick={()=>changeVisibility(matches,false)}>{needle?"隐藏匹配列":"全部隐藏"}</button>
        <div className="grow"/>
        <button className="bare" disabled={!frozen.length} onClick={()=>freeze([])}>取消全部冻结</button>
      </div>
      <div className="line mc-labels"><strong className="grow">显示列</strong><strong>冻结顺序</strong></div>
      <div ref={list} className="mc-list">
        {!matches.length&&<p className="center">未找到匹配的列</p>}
        <div style={{height:virtual.getTotalSize(),position:"relative"}}>
          {virtual.getVirtualItems().map(item=>{
            const name=matches[item.index],i=positions.get(name)
            const action=i===undefined?"冻结":"取消冻结"
            return <div className="line mc-item" key={name} style={{top:item.start}}>
              <label className="grow"><input type="checkbox" aria-label={"显示 "+name} checked={!hidden.has(name)}
                onChange={e=>changeVisibility([name],e.target.checked)}/><span className="clip" title={name}>{name}</span></label>
              {i!==undefined&&<>
                <button className="icon" aria-label={"前移冻结列 "+name} title="向左移" disabled={i===0} onClick={()=>move(i,-1)}><ArrowLeft/></button>
                <small className="accent">{i+1}</small>
                <button className="icon" aria-label={"后移冻结列 "+name} title="向右移" disabled={i===frozen.length-1} onClick={()=>move(i,1)}><ArrowRight/></button>
              </>}
              <button className="mc-pin" aria-pressed={i!==undefined} title={action+" "+name} aria-label={action+" "+name} onClick={()=>pin(name)}>
                {i===undefined?<><Pin/>冻结</>:<><PinOff/>已冻结</>}
              </button>
            </div>
          })}
        </div>
      </div>
      <p>{count?"冻结列按编号固定在左侧。隐藏列仍参与搜索和筛选。":"至少保留一列才能应用。"}</p>
      <div className="buttons">
        <button className="bare" onClick={()=>{hide(new Set());freeze([]);search("")}}>恢复默认</button>
        <div className="grow"/>
        <button onClick={close}>取消</button>
        <button className="primary" disabled={!count} onClick={()=>{layout.apply({hidden:[...hidden],frozen});close()}}>应用列设置</button>
      </div>
    </div>
  </Modal>
}
