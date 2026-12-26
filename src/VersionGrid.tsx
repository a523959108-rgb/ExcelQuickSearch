import {memo, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type MouseEventHandler, type ReactNode} from "react"
import {createPortal} from "react-dom"
import {History, RotateCcw} from "lucide-react"
import {ColumnSizer, fitWidth, useColumnWidths} from "./ColumnSizer"
import {num, type Source} from "./data"
import type {VersionPage} from "../contracts/ipc"
import {changeCount,returnedToFirst,valueView,versionDirectories,type VersionView} from "./versionFilters"
import "./VersionGrid.css"

export type VersionSource=Source & {modifiedMs:number;createdMs:number|null;range?:string;hidden?:boolean;memoryOnly?:boolean;locked?:boolean}
export type {VersionPage,VersionCoverage as Coverage} from "../contracts/ipc"
type VersionRow=VersionPage["rows"][number]
type Props={page:VersionPage;sources:VersionSource[];keys:string[];orderBy?:"created"|"modified"|"manual"}
type Target={anchor:HTMLButtonElement;cell?:{row:VersionRow;column:number}}
const labels={same:"未变",changed:"修改",added:"新增",removed:"删除",ambiguous:"待核对"}
const shades=["1 次","2 次","3–4 次","≥ 5 次"]
const clock=new Intl.DateTimeFormat("zh-CN",{year:"numeric",month:"2-digit",day:"2-digit",hour:"2-digit",minute:"2-digit",second:"2-digit",hourCycle:"h23"})
const time=(ms:number|null)=>ms&&ms>0&&Number.isFinite(new Date(ms).getTime())?ms:0
const date=(ms:number|null)=>time(ms)?clock.format(time(ms)):"日期未知"
const heat=(n:number)=>n>=5?4:n>=3?3:n
const valueText=(v:string|null)=>v===null?"缺失":v===""?"空值":v
const changed=(a:string|null,b:string|null)=>a!==null&&b!==null&&a!==b

function RowState({row,sources}:{row:VersionRow;sources:VersionSource[]}){
  const i=row.status==="ambiguous"?row.rowNumbers.findIndex(n=>n!==null):-1
  const source=sources[i]
  const moves=source?[]:row.rowNumbers.flatMap((n,j)=>{
    if(!j||(n===null)===(row.rowNumbers[j-1]===null))return []
    return ["V"+j+" → V"+(j+1)+(n===null?" 删除":" 新增")]
  })
  return <th scope="row" title={source?source.path+" · "+source.sheet+" · 第 "+row.rowNumbers[i]+" 行":[row.key,...moves].join("\n")}>
    <span className={"vg-state "+row.status}>{moves.length&&row.status==="changed"?"有增删":labels[row.status]}</span>
    {source&&<small> V{i+1} · 第 {row.rowNumbers[i]} 行</small>}
  </th>
}

function context(page:VersionPage,row:VersionRow){
  return [/客户|公司|单位/,/项目|机会点|商机/].flatMap(re=>{
    const candidates=page.headers.flatMap((h,i)=>re.test(h)&&row.cells[i].values.some(Boolean)?[i]:[])
    const i=candidates.find(i=>/名/.test(page.headers[i]))??candidates[0]
    return i===undefined?[]:[page.headers[i]+" · "+cellLabel(row.cells[i])]
  })
}

function Timeline({page,sources,orderBy,target,id,keep,leave,close}:Omit<Props,"keys">&{
  target:Target;id:string;keep:()=>void;leave:()=>void;close:()=>void
}){
  const card=useRef<HTMLDivElement>(null)
  const placement=useRef<DOMRect>()
  const {anchor,cell}=target
  const values=cell?.row.cells[cell.column].values
  const directories=useMemo(()=>versionDirectories(sources),[sources])
  const sortTime=(s:VersionSource)=>orderBy==="created"?time(s.createdMs)||time(s.modifiedMs):time(s.modifiedMs)
  const steps=sources.map((s,i)=>({s,i,stats:page.stats.byVersion[i]}))
    .filter(({i,stats})=>i>0&&(values?changed(values[i-1],values[i]):stats&&
      (stats.changedCells||stats.added||stats.removed||page.structure.some(v=>v.version===i))))
  if(orderBy!=="manual")steps.sort((a,b)=>(sortTime(a.s)||Infinity)-(sortTime(b.s)||Infinity)||a.i-b.i)
  const latest=steps.at(-1)
  const order=orderBy==="manual"?"手动顺序":orderBy==="modified"?"最后修改时间":"创建时间"
  const title=cell?page.headers[cell.column]+" · "+cell.row.key:sources.at(-1)?.sheet
  useLayoutEffect(()=>{
    const el=card.current!
    const rect=anchor.getBoundingClientRect()
    placement.current=rect
    el.style.maxHeight=""
    const {offsetWidth:w,offsetHeight:h}=el
    const width=window.innerWidth,height=window.innerHeight
    let left=rect.right+4,top=rect.top+(rect.height-h)/2
    if(left+w>width-8){
      left=rect.left-w-4
      if(left<8){
        left=rect.left+(rect.width-w)/2
        const above=rect.top-12,below=height-rect.bottom-12
        el.style.maxHeight=Math.max(above,below)+"px"
        top=below>=above?rect.bottom+4:rect.top-el.offsetHeight-4
      }
    }
    el.style.left=Math.max(8,Math.min(left,width-w-8))+"px"
    el.style.top=Math.max(8,Math.min(top,height-el.offsetHeight-8))+"px"
    el.scrollTop=0
    anchor.setAttribute("aria-describedby",id)
    return ()=>anchor.removeAttribute("aria-describedby")
  },[target,id])
  useEffect(()=>{
    function escape(e:KeyboardEvent){
      if(e.key!=="Escape")return
      e.preventDefault();e.stopPropagation()
      if(card.current?.contains(document.activeElement))anchor.focus({preventScroll:true})
      close()
    }
    function scroll(e:Event){
      if(card.current?.contains(e.target as Node))return
      // Keyboard focus can queue a scroll event before the card is positioned.
      const rect=anchor.getBoundingClientRect()
      if(rect.left!==placement.current?.left||rect.top!==placement.current?.top)close()
    }
    window.addEventListener("keydown",escape,true)
    window.addEventListener("scroll",scroll,true)
    window.addEventListener("resize",close)
    return ()=>{
      window.removeEventListener("keydown",escape,true)
      window.removeEventListener("scroll",scroll,true)
      window.removeEventListener("resize",close)
    }
  },[anchor,close])
  return createPortal(<div id={id} ref={card} role="region" aria-label="修改时间轴" className="vg-timeline" tabIndex={-1}
    onMouseEnter={keep} onMouseLeave={leave} onFocus={keep} onBlur={leave}>
    <div className="vg-title"><strong>{title}</strong>
      {cell&&<>{context(page,cell.row).map(t=><p key={t}>{t}</p>)}<p>修改 {cell.row.cells[cell.column].count} 次 · 源自 {sources.at(-1)?.sheet}</p></>}
      {latest&&<div>最近变化 · V{latest.i+1}　{orderBy==="manual"?"":date(sortTime(latest.s))}</div>}
      <small>按{order}排列 · 本机文件属性（本地时区）<br/>下载时间可能影响日期，实际在线编辑时刻未知</small>
    </div>
    <ol>{steps.map(({s,i,stats})=><li key={i}>
      <div className="line"><b>V{i} → V{i+1}</b><small title={s.path+" · "+s.sheet+" · "+(s.range||s.block)}>{directories[i]&&directories[i]+"/"}{s.file} · {s.sheet}{cell?" · 第 "+cell.row.rowNumbers[i]+" 行":""}</small></div>
      {values&&cell?<div className="vg-values">
        <span>{valueText(values[i-1])}</span> → <strong>{valueText(values[i])}</strong>
        {returnedToFirst(values,i)&&<small> 已还原</small>}
      </div>:<div>修改 {num(stats.changedCells)} 格 · 新增 {num(stats.added)} 行 · 删除 {num(stats.removed)} 行
        {page.structure.filter(v=>v.version===i).map(v=><div key={v.field}>{v.added?"新增字段":"删除字段"} · {v.field}</div>)}</div>}
      <div className="vg-dates">
        <span>本地创建　{date(s.createdMs)}{orderBy==="created"&&!time(s.createdMs)&&!!time(s.modifiedMs)&&"（按修改时间排序）"}</span>
        <span>最后修改　{date(s.modifiedMs)}</span>
      </div>
    </li>)}</ol>
  </div>,anchor.closest("dialog")??document.body)
}

function useTimeline({page,sources,orderBy="created"}:Omit<Props,"keys">){
  const id=useId()
  const [target,show]=useState<Target>()
  const timer=useRef<number>()
  function keep(){window.clearTimeout(timer.current)}
  function close(){keep();show(undefined)}
  function leave(){keep();timer.current=window.setTimeout(close,200)}
  useEffect(()=>{close();return keep},[page])
  function trigger(cell?:Target["cell"]){
    return {
      onMouseEnter:({currentTarget:anchor}:{currentTarget:HTMLButtonElement})=>{
        keep()
        timer.current=window.setTimeout(()=>show({anchor,cell}),250)
      },
      onMouseLeave:leave,
      onFocus:({currentTarget:anchor}:{currentTarget:HTMLButtonElement})=>{keep();show({anchor,cell})},
      onBlur:leave,
      onClick:({currentTarget:anchor,detail}:{currentTarget:HTMLButtonElement;detail:number})=>{
        keep()
        show({anchor,cell})
        if(detail===0)window.requestAnimationFrame(()=>document.getElementById(id)?.focus({preventScroll:true}))
      }
    }
  }
  const card=target&&<Timeline key={target.cell?target.cell.column+"-"+target.cell.row.key:"sheet"} id={id} target={target}
    sources={sources} page={page} orderBy={orderBy} keep={keep} leave={leave} close={close}/>
  return {trigger,card,close}
}

function hasChanges(page:VersionPage){
  return page.stats.changedCells+page.stats.added+page.stats.removed>0||page.structure.length>0
}

export function VersionTimelineButton({page,sources,orderBy,children,onClick}:Omit<Props,"keys">&{
  children?:ReactNode;onClick?:MouseEventHandler<HTMLButtonElement>
}){
  const {trigger,card,close}=useTimeline({page,sources,orderBy})
  const enabled=hasChanges(page)
  const sheet=sources.at(-1)?.sheet
  const events=enabled?trigger():undefined
  return <>
    <button type="button" className="bare" disabled={!enabled&&!onClick} aria-label={onClick?undefined:sheet+" 修改时间轴"} {...events}
      onClick={onClick?e=>{close();onClick(e)}:events?.onClick}>
      {children??<><History/><strong className="clip">{sheet}</strong></>}
    </button>
    {card}
  </>
}

function cellLabel(cell:VersionRow["cells"][number]){
  const last=cell.values.at(-1)
  const value=last===null?cell.values.slice().reverse().find(v=>v!==null):last
  return value==null?"—":valueText(value)
}

type VersionColumn={name:string;index:number;key:boolean}
// Width changes only update the colgroup. Keep long values and timeline
// triggers mounted without reconciling every row on each pointer move.
const VersionBody=memo(function VersionBody({page,sources,columns,orderBy}:Omit<Props,"keys">&{columns:VersionColumn[]}){
  const {trigger,card}=useTimeline({page,sources,orderBy})
  return <>
    <tbody>{page.rows.map((row,r)=><tr key={r}>
      <RowState row={row} sources={sources}/>
      {columns.map(({name,index})=>{
        const cell=row.cells[index]
        const label=cellLabel(cell)
        const missing=cell.values.at(-1)===null&&row.status!=="ambiguous"&&cell.values.some(v=>v!=null)
        return <td key={index} data-heat={cell.excluded?0:heat(cell.count)} className={missing?"vg-past":""}>
          {cell.count>0?<button type="button" className={cell.excluded?"vg-excluded":undefined} aria-label={row.key+" "+name+" "+(missing?"最新版缺失，历史值 ":"")+label+" 修改 "+cell.count+" 次"+(cell.excluded?"，未命中筛选":"")} {...trigger({row,column:index})}>
            <span className="clip">{label}</span><b>{num(cell.count)} 次</b>
          </button>:<span className="clip" title={missing?"最新版缺失 · "+label:label}>{label}</span>}
        </td>
      })}
    </tr>)}</tbody>
    {card}
  </>
})

export function VersionGrid({page,sources,keys,orderBy="created",view="all",field,chooseField}:Props&{
  view?:VersionView;field?:string;chooseField?:(field?:string)=>void
}){
  const [widths,setWidth,resetWidths]=useColumnWidths("versions",page.headers)
  const changes=useMemo(()=>new Map((page.fieldChanges??[]).map(item=>[item.column,item])),[page.fieldChanges])
  const columns=useMemo(()=>{
    const active=(index:number)=>{
      if(field)return field===page.headers[index]
      const item=changes.get(index)
      return valueView(view)&&!!item&&changeCount(item,view)>0
    }
    return page.headers.map((name,index)=>({name,index,key:keys.includes(name),active:active(index)}))
      .sort((a,b)=>Number(b.key)-Number(a.key)||Number(b.active)-Number(a.active))
  },[page.headers,keys,view,field,changes])
  const scroller=useRef<HTMLDivElement>(null)
  const [draft,preview]=useState<{name:string;w:number}>()
  const statusWidth=page.stats.ambiguous?178:78
  const width=(name:string)=>draft?.name===name?draft.w:typeof widths[name]==="number"?widths[name]:168
  const total=columns.reduce((w,c)=>w+width(c.name),statusWidth)
  function resize(name:string,w:number){
    let start=0
    for(const c of columns){
      if(c.name===name)break
      start+=width(c.name)
    }
    const el=scroller.current
    if(el&&start<el.scrollLeft)el.scrollLeft=start
    setWidth(name,w)
  }
  function fit({name,index}:VersionColumn){
    const values=page.rows.map(row=>{
      const cell=row.cells[index]
      return cellLabel(cell)+(cell.count?"　 "+num(cell.count)+" 次":"")
    })
    const stats=changes.get(index)
    resize(name,fitWidth(name+(stats?"　 "+num(stats.changedCells)+" 格":""),values,32))
  }
  return <div className="version-grid">
    <div className="vg-bar line">
      <VersionTimelineButton page={page} sources={sources} orderBy={orderBy}/>
      <small className="grow clip">{hasChanges(page)?"时间轴 · 悬停或 Tab 聚焦，Enter 阅读，Esc 关闭":"无可确认的修改"}</small>
      {Object.keys(widths).length>0&&<button type="button" className="bare vg-reset" onClick={resetWidths}><RotateCcw/>恢复默认列宽</button>}
      <div className="line vg-legend">{shades.map((text,i)=><span key={text} data-heat={i+1}>{text}</span>)}</div>
    </div>
    <div ref={scroller} className="vg-scroll">
      {!page.rows.length?<p className="center">{!page.rows.length&&page.structure.length&&!(page.stats.changedCells||page.stats.added||page.stats.removed||page.stats.ambiguous)?"仅结构有变化。悬停或聚焦工作表名查看增删字段。":"当前条件下没有记录"}</p>:<table aria-label="版本差异" style={{width:total}}>
        <colgroup><col style={{width:statusWidth}}/>{columns.map(c=><col key={c.index} style={{width:width(c.name)}}/>)}</colgroup>
        <thead><tr><th>状态</th>{columns.map(c=>{
          const summary=changes.get(c.index)
          const title=summary?c.name+" · 全表 "+num(summary.changedCells)+" 格，修改 "+num(summary.changes)+" 次，首尾值不同 "+num(summary.net)+" 格，曾还原 "+num(summary.restored)+" 格":c.name
          return <th scope="col" key={c.index} title={title} className={c.active?"vg-selected":c.key?"accent":""}>
            {summary&&chooseField?<button type="button" className="vg-field-count" aria-pressed={field===c.name}
              aria-label={(field===c.name?"取消筛选":"筛选")+c.name+"的修改，"+num(summary.changedCells)+" 格"}
              title={title+(field===c.name?"。点击取消此字段筛选。":"。点击筛选此字段。")}
              onClick={()=>chooseField(field===c.name?undefined:c.name)}>
              <span className="clip">{c.name}</span><b>{num(summary.changedCells)} 格</b>
            </button>:c.name}
            <ColumnSizer name={c.name} width={width(c.name)} onChange={w=>resize(c.name,w)} onPreview={w=>preview(w===undefined?undefined:{name:c.name,w})} onFit={()=>fit(c)}/>
          </th>})}</tr></thead>
        <VersionBody page={page} sources={sources} columns={columns} orderBy={orderBy}/>
      </table>}
    </div>
  </div>
}
