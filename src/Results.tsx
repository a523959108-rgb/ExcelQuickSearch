import { useRef, useState } from "react"
import { ChevronDown, Columns3, FileSpreadsheet, Pin, PinOff, PanelRightOpen } from "lucide-react"
import { address, visible, groupBySource, type Hit, type Columns } from "./data"

export interface Selection { pins: boolean; rows: Map<number,Hit> }
export const emptySelection = (): Selection => ({pins:false,rows:new Map()})
type ResultProps = {
  items:Hit[]; pins:boolean; columns:Columns; chosen:Selection; query:string; busy:boolean
  onChange:(selection:Selection)=>void
  onPin:(hit:Hit,pins:boolean)=>void
  onDetail:(hit:Hit,pins:boolean)=>void
  onOpen:(hit:Hit,pins:boolean)=>void
  onColumns:(hit:Hit)=>void
}
function highlight(text:string,regex:RegExp|null) {
  if (!regex || text.length>5000) return text
  return text.split(regex).map((part,i)=> i%2 ? <mark key={i}>{part}</mark> : part)
}

function Group({items,pins,chosen,columns,query,busy,onPin,onChange,onDetail,onOpen,onColumns}:ResultProps) {
  const [collapsed,setCollapsed]=useState(false)
  const anchor=useRef<number|null>(null)
  const first=items[0], shown=visible(first,columns)
  const selected=chosen.pins===pins ? chosen.rows : new Map<number,Hit>()
  const all=items.every(item=>selected.has(item.id))
  const some=!all && items.some(item=>selected.has(item.id))
  const parts=query.split(/[\s|"]+/).filter(s=>s&&!s.startsWith("-")&&!/^(file|sheet):/i.test(s))
    .map(s=>s.split(":").pop()!.replace(/^=/,"")).filter(Boolean).slice(0,20)
    .map(s=>s.replace(/[.*+?^${}()|[\]\\]/g,"\\$&"))
  const regex=parts.length ? new RegExp("("+parts.join("|")+")","gi") : null
  function change(subset:Hit[],checked:boolean) {
    const rows=new Map(selected)
    for (const hit of subset) checked ? rows.set(hit.id,hit) : rows.delete(hit.id)
    onChange({pins,rows})
  }
  const pinTitle=(item:Hit)=>pins ? "取消固定" : item.pinned ? "已固定，打开对照区" : "固定到对照区"
  return <article className="group">
    <header className="line">
      <button className="icon" title={collapsed?"展开":"折叠"} onClick={()=>setCollapsed(!collapsed)}><ChevronDown className={collapsed?"closed":""}/></button>
      <FileSpreadsheet className="accent"/>
      <strong className="clip" title={first.path}>{first.file}</strong>
      <span className="clip" title={first.sheet+" / "+first.block}>{first.sheet} · {first.block}</span>
      <small>{items.length} 行</small>
      <button className="bare" style={{marginLeft:"auto"}} onClick={()=>onColumns(first)}><Columns3/>显示列 {shown.length}/{first.headers.length}</button>
    </header>
    {!collapsed&&<div className="sheet">
      <table>
        <thead><tr>
          <th className="lead"><input aria-label="选择本页本组全部" type="checkbox" checked={all}
            ref={el=>{if(el)el.indeterminate=some}} onChange={()=>{anchor.current=null;change(items,!all)}}/>原表位置</th>
          {shown.map(i=><th key={i} title={first.headers[i]}>{first.headers[i]}</th>)}
          <th className="trail">详情</th>
        </tr></thead>
        <tbody>{items.map((hit,index)=><tr key={hit.id} className={selected.has(hit.id)?"picked":""}
          onDoubleClick={()=>onOpen(hit,pins)}>
          <td className="lead" onDoubleClick={e=>e.stopPropagation()}><div className="line">
            <input type="checkbox" aria-label={"选择 "+address(hit)} checked={selected.has(hit.id)}
              onChange={e=>{
                const prev=anchor.current==null?-1:items.findIndex(item=>item.id===anchor.current)
                const range=(e.nativeEvent as MouseEvent).shiftKey&&prev>=0 ?
                  items.slice(Math.min(index,prev),Math.max(index,prev)+1) : [hit]
                change(range,e.target.checked)
                anchor.current=hit.id
              }}/>
            <button className={hit.pinned||pins?"icon accent":"icon"} title={pinTitle(hit)} disabled={busy} onClick={()=>onPin(hit,pins)}>
              {pins?<PinOff/>:<Pin fill={hit.pinned?"currentColor":"none"}/>}
            </button>
            <span title={address(hit)} className="clip">{address(hit)}</span>
            {hit.stale&&<span className="warn" title="上次同步的快照">旧</span>}
          </div></td>
          {shown.map(i=><td key={i} title={hit.values[i]}>{highlight(hit.values[i],regex)}</td>)}
          <td className="trail" onDoubleClick={e=>e.stopPropagation()}>
            <button title="查看详情" className="icon" onClick={()=>onDetail(hit,pins)}><PanelRightOpen/></button>
          </td>
        </tr>)}</tbody>
      </table>
    </div>}
  </article>
}
export function Results(props:ResultProps) {
  return <>{groupBySource(props.items).map(([key,items])=><Group {...props} items={items} key={key}/>)}</>
}
