import {useEffect, useMemo, useState, Fragment} from "react"
import {ChevronLeft, ChevronRight, Copy, EyeOff, Filter, FilterX, MoveHorizontal, Pin, PinOff, RotateCcw, Search, X} from "lucide-react"
import {sheetLabel, isSplitSource, splitOrdinal, rowLabel, copyText, engine, limit as defaultLimit, num, type UI, type Patch, type Hit, type Page, type SourceFilter, type Source} from "./data"
import {nextScreenId} from "./screenId"
import {SourceFilterMenu,filterLabel} from "./SourceFilterMenu"
import {MasterColumnsButton,useMasterColumns} from "./MasterColumns"
import {useMasterViewport} from "./MasterViewport"
import {ColumnSizer,fitWidth,useColumnWidths} from "./ColumnSizer"
import {useTableMenu,type Action} from "./TableMenu"
import "./LookupSource.css"

type Props = {
  source:Source
  pref:UI
  patch:Patch
  dbId:string
  revision?:number
  onlineOnly?:boolean
  visibleOnly?:boolean
  selected?:{id:number; column:string}
  choose:(hit:Hit,column:string)=>void
  filter:string
  sourceFilters?:SourceFilter[]
  changeFilter:(s:string,filters:SourceFilter[])=>void
  notify:(s:string)=>void
  problem:(s:string)=>void
  preferredFields:string[]
}

const noFilters:SourceFilter[]=[]

export function LookupSource({source,pref,patch,dbId,revision,onlineOnly,visibleOnly,selected,choose,filter,sourceFilters=noFilters,changeFilter,preferredFields,notify,problem}:Props) {
  const {fileId,sheet,block,headers}=source
  const layout=useMasterColumns(source,pref,patch,preferredFields)
  // Rows include the full cell values and metadata, even for hidden columns.
  const limit=Math.max(1,Math.min(defaultLimit,Math.floor(20000/Math.max(1,headers.length))))
  const [offset,flip]=useState(0)
  const [ime,compose]=useState(false)
  const [attempt,retry]=useState(0)
  const [menu,openMenu]=useState<{column:string;anchor:DOMRect}>()
  const scope=useMemo(()=>({dbId,revision,query:filter,fileId,sheet,block,onlineOnly,visibleOnly,groupBy:"sheet",
    sourceFilters:sourceFilters.map(f=>({column:f.column,values:f.values.map(v=>v.key)}))}),
    [dbId,revision,filter,fileId,sheet,block,onlineOnly,visibleOnly,sourceFilters])
  const request=useMemo(()=>({...scope,limit,offset}),[scope,offset,attempt,limit])
  function updateFilter(rule:SourceFilter) {
    const others=sourceFilters.filter(f=>f.column!==rule.column)
    changeFilter(filter,rule.values.length?[...others,rule]:others)
    openMenu(undefined)
  }
  const [reply,setReply]=useState<{request:typeof request;page?:Page;error?:string}>()
  const {page,error}=!ime&&reply?.request===request ? reply : {}
  useEffect(()=>flip(0),[scope,limit])
  useEffect(()=>{
    if (ime) return
    let live=true,pending=false
    const screenId=nextScreenId()
    const timer=setTimeout(()=>{
      pending=true
      engine<Page>("search",{...request,screenId}).then(page=>{
        if (live) setReply({request,page})
      }).catch(e=>{
        if (live) setReply({request,error:String(e)})
      }).finally(()=>{pending=false})
    },filter&&!offset ? 150 : 0)
    return ()=>{live=false;clearTimeout(timer);if(pending)void engine("cancel_screen",{screenId}).catch(()=>{})}
  },[request,ime])

  const rows=page?.items??[]
  const [savedWidths,setWidth]=useColumnWidths("master:"+dbId+":"+layout.key,headers)
  const [preview,previewWidth]=useState<{name:string;width:number}>()
  const widths=useMemo(()=>preview?{...savedWidths,[preview.name]:preview.width}:savedWidths,[preview,savedWidths])
  const {scroller,shown,fixed,left,before,after,rowWidth,tableWidth,moveFocus,revealStart}=useMasterViewport(layout,rows,widths)
  function applyWidth(name:string,width?:number){
    // Fitting a partially scrolled column can shrink it behind the frozen pane.
    revealStart(name)
    setWidth(name,width)
  }
  function fit(name:string,index:number){
    applyWidth(name,fitWidth(name,rows.map(hit=>hit.values[index]??""),56))
  }
  const context=useTableMenu(page)
  function menuFor(e:React.MouseEvent){
    const cell=(e.target as HTMLElement).closest<HTMLElement>("[data-col]")
    if(!cell)return
    const column=layout.columns[Number(cell.dataset.col)]
    if(!column)return
    const {name,index,frozen}=column
    const hit=rows[Number(cell.closest("tr")?.dataset.row)]
    const value=hit?.values[index]??""
    const rect=cell.getBoundingClientRect()
    const actions:Action[]=[]
    if(hit)actions.push({label:"按此值联查",icon:Search,disabled:!value.trim(),run:()=>choose(hit,name)})
    actions.push({label:hit?"复制单元格":"复制列名",icon:Copy,disabled:!!hit&&!value.trim(),run:()=>{
      void copyText(hit?value:name).then(()=>notify(hit?"已复制单元格":"已复制列名")).catch(e=>problem(String(e)))
    }})
    const filters:Action[]=[{label:"筛选主表列…",icon:Filter,run:()=>openMenu({column:name,anchor:rect})}]
    const rule=sourceFilters.find(f=>f.column===name)
    if(rule)filters.push({label:"清除此列筛选",icon:FilterX,run:()=>updateFilter({...rule,values:[]})})
    const unpin=layout.frozen.filter(c=>c!==name)
    context.open(e,name,actions,filters,[
      {label:"适应本页内容",icon:MoveHorizontal,run:()=>fit(name,index)},
      {label:"恢复默认列宽",icon:RotateCcw,disabled:typeof widths[name]!=="number",run:()=>applyWidth(name)},
      {label:frozen?"取消冻结":"冻结此列",icon:frozen?PinOff:Pin,run:()=>layout.apply({hidden:layout.hidden,frozen:frozen?unpin:[...unpin,name]})},
      {label:"隐藏此列",icon:EyeOff,disabled:layout.columns.length===1,run:()=>layout.apply({hidden:[...layout.hidden,name],frozen:unpin})}
    ])
  }
  const active=selected&&shown.some(c=>c.name===selected.column)&&rows.some(h=>h.id===selected.id&&h.values[headers.indexOf(selected.column)]?.trim())
  const first=active?undefined:rows.find(h=>shown.some(c=>h.values[c.index]?.trim()))
  const firstCol=first&&shown.find(c=>first.values[c.index]?.trim())
  const busy=!error&&!page
  return <section className="lookup-source" aria-label="主表">
    <div className="line ls-bar">
      <strong title={[source.path,sheetLabel(source)].join(" · ")}>主表</strong>
      <div className="line grow ls-filter">
        <Search/>
        <input className="grow" aria-label="筛选主表" placeholder="搜索主表" value={filter}
          onCompositionStart={()=>compose(true)} onCompositionEnd={()=>compose(false)}
          onChange={e=>changeFilter(e.target.value,sourceFilters)}/>
        {filter&&<button className="icon" title="清空主表搜索" onClick={()=>changeFilter("",sourceFilters)}><X/></button>}
      </div>
      <MasterColumnsButton layout={layout}/>
      <small aria-live="polite">{page&&<>
        {rows.length>0&&<>{num(offset+1)}–{num(offset+rows.length)} / </>}{page.total===null?"…":num(page.total)} 行
      </>}</small>
      <button className="icon" title="主表上一页" disabled={busy||!offset} onClick={()=>flip(Math.max(0,offset-limit))}><ChevronLeft/></button>
      <button className="icon" title="主表下一页" disabled={!page?.hasMore} onClick={()=>flip(offset+limit)}><ChevronRight/></button>
    </div>
    {layout.frozen.length>fixed&&<small className="ls-notice">当前可固定前 {fixed} 列，拉宽主表可固定更多列。</small>}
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
    {context.view}
    {menu&&<SourceFilterMenu key={menu.column} {...menu} scope={scope} current={sourceFilters.find(f=>f.column===menu.column)}
      apply={updateFilter} close={()=>openMenu(undefined)}/>}
    <div ref={scroller} className="ls-scroll" aria-busy={busy} style={{scrollPaddingLeft:left}}>
      {error?<div className="center"><p className="error">{error}</p><button onClick={()=>retry(n=>n+1)}>重试</button></div>
      :<><table onContextMenu={menuFor} aria-label={sheet+" 主表"} aria-colcount={layout.columns.length+1} onKeyDown={moveFocus} style={{width:tableWidth}}>
        <colgroup>
          <col style={{width:rowWidth}}/>
          {shown.map((c,i)=><Fragment key={c.name}>
            {i===fixed&&before>0&&<col style={{width:before}}/>}
            <col style={{width:c.width}}/>
          </Fragment>)}
          {after>0&&<col style={{width:after}}/>}
        </colgroup>
        <thead><tr><th scope="col" title={isSplitSource(source)?splitOrdinal:undefined}>{rowLabel(source)}</th>
          {shown.map((c,i)=>{
            const active=sourceFilters.some(f=>f.column===c.name)
            return <Fragment key={c.name}>
              {i===fixed&&before>0&&<th className="ls-gap" aria-hidden/>}
              <th scope="col" data-col={c.pos} className={c.className+(c.preferred?" ls-priority":"")} style={c.style} aria-colindex={c.pos+2}>
                <button className={"ls-column"+(active?" filtered":"")} title={"筛选主表 · "+c.name+(i<fixed?"（已冻结）":"")}
                  aria-label={"筛选主表列 "+c.name} aria-haspopup="dialog" aria-expanded={menu?.column===c.name}
                  onClick={e=>openMenu({column:c.name,anchor:e.currentTarget.getBoundingClientRect()})}>
                  {i<fixed&&<Pin/>}<span className="clip">{c.name}</span><Filter/>
                </button>
                <ColumnSizer name={c.name} width={c.width} onChange={w=>applyWidth(c.name,w)} onFit={()=>fit(c.name,c.index)}
                  onPreview={width=>previewWidth(width===undefined?undefined:{name:c.name,width})}/>
              </th>
            </Fragment>
          })}
          {after>0&&<th className="ls-gap" aria-hidden/>}
        </tr></thead>
        <tbody>{rows.map((hit,r)=><tr key={hit.id} data-row={r}>
          <th scope="row">{hit.row}</th>
          {shown.map((c,i)=>{
            const value=hit.values[c.index]
            const picked=selected?.id===hit.id&&selected.column===c.name
            const enter=picked||(hit===first&&c===firstCol)
            return <Fragment key={c.name}>
              {i===fixed&&before>0&&<td className="ls-gap" aria-hidden/>}
              <td className={c.className} style={c.style} data-col={c.pos} aria-colindex={c.pos+2}>
                {value?.trim()&&<button type="button" title={value} aria-pressed={picked} tabIndex={enter?0:-1}
                  onClick={()=>choose(hit,c.name)}>{value}</button>}
              </td>
            </Fragment>
          })}
          {after>0&&<td className="ls-gap" aria-hidden/>}
        </tr>)}</tbody>
      </table>
      {!rows.length&&<p className="center">{busy?"正在读取主表…":filter||sourceFilters.length?"主表中没有匹配的行":"主表暂无数据"}</p>}</>}
    </div>
  </section>
}
