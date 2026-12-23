import {useEffect, useMemo, useState, type KeyboardEvent} from "react"
import {ChevronLeft, ChevronRight, Filter, Search, X} from "lucide-react"
import {distinct, engine, limit, num, type Hit, type Page, type SourceFilter, type Source} from "./data"
import {SourceFilterMenu,filterLabel} from "./SourceFilterMenu"
import "./LookupSource.css"

type Props = {
  source:Source
  dbId:string
  revision?:number
  onlineOnly?:boolean
  visibleOnly?:boolean
  selected?:{id:number; column:string}
  choose:(hit:Hit,column:string)=>void
  filter:string
  sourceFilters?:SourceFilter[]
  changeFilter:(s:string,filters:SourceFilter[])=>void
  preferredFields:string[]
}

const noFilters:SourceFilter[]=[]

// Keep a single tab stop in the table. Arrow keys skip empty cells.
function moveFocus(e:KeyboardEvent<HTMLTableElement>) {
  if (!(e.target instanceof HTMLButtonElement) || e.altKey || e.metaKey || e.ctrlKey) return
  const cell=e.target.closest("td")
  const row=cell?.parentElement
  if (!cell || !(row instanceof HTMLTableRowElement)) return
  const rows=e.currentTarget.tBodies[0].rows
  let r=row.sectionRowIndex, c=cell.cellIndex, dx=0, dy=0
  switch (e.key) {
    case "ArrowUp": dy=-1; break
    case "ArrowDown": dy=1; break
    case "ArrowLeft": dx=-1; break
    case "ArrowRight": dx=1; break
    case "Home": c=0; dx=1; break
    case "End": c=row.cells.length; dx=-1; break
    default: return
  }
  e.preventDefault()
  for (r+=dy,c+=dx; rows[r]?.cells[c]; r+=dy,c+=dx) {
    const next=rows[r].cells[c].querySelector("button")
    if (next) {
      next.focus({preventScroll:true})
      next.scrollIntoView({block:"nearest",inline:"nearest"})
      return
    }
  }
}

export function LookupSource({source,dbId,revision,onlineOnly,visibleOnly,selected,choose,filter,sourceFilters=noFilters,changeFilter,preferredFields}:Props) {
  const {fileId,sheet,block,headers}=source
  const [offset,flip]=useState(0)
  const [ime,compose]=useState(false)
  const [attempt,retry]=useState(0)
  const [menu,openMenu]=useState<{column:string;anchor:DOMRect}>()
  const scope=useMemo(()=>({dbId,revision,query:filter,fileId,sheet,block,onlineOnly,visibleOnly,groupBy:"sheet",
    sourceFilters:sourceFilters.map(f=>({column:f.column,values:f.values.map(v=>v.key)}))}),
    [dbId,revision,filter,fileId,sheet,block,onlineOnly,visibleOnly,sourceFilters])
  const request=useMemo(()=>({...scope,limit,offset}),[scope,offset,attempt])
  function updateFilter(rule:SourceFilter) {
    const others=sourceFilters.filter(f=>f.column!==rule.column)
    changeFilter(filter,rule.values.length?[...others,rule]:others)
    openMenu(undefined)
  }
  const [reply,setReply]=useState<{request:typeof request;page?:Page;error?:string}>()
  const {page,error}=!ime&&reply?.request===request ? reply : {}
  useEffect(()=>flip(0),[scope])
  useEffect(()=>{
    if (ime) return
    let live=true
    const timer=setTimeout(()=>{
      engine<Page>("search",request).then(page=>{
        if (live) setReply({request,page})
      }).catch(e=>{
        if (live) setReply({request,error:String(e)})
      })
    },filter&&!offset ? 150 : 0)
    return ()=>{live=false;clearTimeout(timer)}
  },[request,ime])

  const fields=distinct([...preferredFields.filter(c=>headers.includes(c)),...headers])
  const columns=fields.map(name=>({name,index:headers.indexOf(name),preferred:preferredFields.includes(name)}))
  const rows=page?.items??[]
  const active=selected&&rows.some(h=>h.id===selected.id&&h.values[headers.indexOf(selected.column)]?.trim())
  const first=active?undefined:rows.find(h=>columns.some(c=>h.values[c.index]?.trim()))
  const firstCol=first&&columns.find(c=>first.values[c.index]?.trim())
  const busy=!error&&!page
  return <section className="lookup-source" aria-label="主表">
    <div className="line ls-bar">
      <strong title={[source.path,sheet,block].join(" · ")}>主表</strong>
      <div className="line grow ls-filter">
        <Search/>
        <input className="grow" aria-label="筛选主表" placeholder="搜索主表" value={filter}
          onCompositionStart={()=>compose(true)} onCompositionEnd={()=>compose(false)}
          onChange={e=>changeFilter(e.target.value,sourceFilters)}/>
        {filter&&<button className="icon" title="清空主表搜索" onClick={()=>changeFilter("",sourceFilters)}><X/></button>}
      </div>
      <small aria-live="polite">{page&&<>
        {rows.length>0&&<>{num(offset+1)}–{num(offset+rows.length)} / </>}{page.total===null?"…":num(page.total)} 行
      </>}</small>
      <button className="icon" title="主表上一页" disabled={busy||!offset} onClick={()=>flip(Math.max(0,offset-limit))}><ChevronLeft/></button>
      <button className="icon" title="主表下一页" disabled={!page?.hasMore} onClick={()=>flip(offset+limit)}><ChevronRight/></button>
    </div>
    {!!sourceFilters.length&&<div className="line ls-rules">
      <div className="line grow">{sourceFilters.map(rule=>{
        const label=filterLabel(rule)
        return <div key={rule.column} className="line ls-rule">
          <button className="clip" title={label} onClick={e=>openMenu({column:rule.column,anchor:e.currentTarget.getBoundingClientRect()})}>{label}</button>
          <button aria-label={"清除主表筛选 "+rule.column} onClick={()=>updateFilter({...rule,values:[]})}><X/></button>
        </div>
      })}</div>
      <button className="bare" onClick={()=>changeFilter(filter,[])}>清空列筛选</button>
    </div>}
    {menu&&<SourceFilterMenu key={menu.column} {...menu} scope={scope} current={sourceFilters.find(f=>f.column===menu.column)}
      apply={updateFilter} close={()=>openMenu(undefined)}/>}
    <div className="ls-scroll" aria-busy={busy}>
      {error?<div className="center"><p className="error">{error}</p><button onClick={()=>retry(n=>n+1)}>重试</button></div>
      :<><table aria-label={sheet+" 主表"} onKeyDown={moveFocus}>
        <thead><tr><th scope="col">行号</th>
          {columns.map(c=>{
            const active=sourceFilters.some(f=>f.column===c.name)
            return <th scope="col" key={c.name} className={c.preferred?"ls-priority":""}>
              <button className={"ls-column"+(active?" filtered":"")} title={"筛选主表 · "+c.name}
                aria-label={"筛选主表列 "+c.name} aria-haspopup="dialog" aria-expanded={menu?.column===c.name}
                onClick={e=>openMenu({column:c.name,anchor:e.currentTarget.getBoundingClientRect()})}>
                <span className="clip">{c.name}</span><Filter/>
              </button>
            </th>
          })}
        </tr></thead>
        <tbody>{rows.map(hit=><tr key={hit.id}>
          <th scope="row">{hit.row}</th>
          {columns.map(c=>{
            const value=hit.values[c.index]
            const picked=selected?.id===hit.id&&selected.column===c.name
            const enter=picked||(hit===first&&c===firstCol)
            return <td key={c.name}>
              {value?.trim()&&<button type="button" title={value} aria-pressed={picked} tabIndex={enter?0:-1}
                onClick={()=>choose(hit,c.name)}>{value}</button>}
            </td>
          })}
        </tr>)}</tbody>
      </table>
      {!rows.length&&<p className="center">{busy?"正在读取主表…":filter||sourceFilters.length?"主表中没有匹配的行":"主表暂无数据"}</p>}</>}
    </div>
  </section>
}
