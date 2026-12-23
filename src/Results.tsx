import {useState,useEffect,useRef} from "react"
import {useVirtualizer} from "@tanstack/react-virtual"
import {ChevronLeft,ChevronRight,KeyRound,ArrowUpDown,ArrowDown,ArrowUp,ChevronDown,Columns3,FileSpreadsheet,ListFilter,Pin,PanelRightOpen,GripVertical,PanelBottom,Trash2,FolderPlus} from "lucide-react"
import {address,limit,groups,visible,schema,num,distinct,getValue,type Group,type Page,type Query,type Hit,type Patch,type UI,type Choice,type Area,type Sort,type Rule} from "./data"
import {Modal} from "./Chrome"
import {Tick,Text} from "./Control"

export interface Board{
 fold?:{closed:boolean};groupPage?:(group:string,offset:number)=>Promise<Hit[]>
 anchors?:Record<string,Anchor>
 area:Area;pref:UI;patch:Patch;items:Hit[];choice:Choice;pick:(sel:Choice)=>void
 query?:Query;change?:(q:Query)=>void;page?:Page;compact?:boolean;cards?:boolean;hideSource?:boolean
 detail:(r:Hit)=>void;open:(r:Hit)=>void;pin:(r:Hit)=>void;collect:(r:Hit)=>void
 drop?:(hit:Hit,before:Hit)=>void;remove?:(r:Hit)=>void
 allIds?:(group:string)=>Promise<number[]>;problem:(s:string)=>void
}
type Anchor={id:number;column?:string}
type Range={from:Anchor;to:Anchor;append:boolean}
function toggle(sel:Choice,ids:number[],checked:boolean,invert=false){
 const set=new Set(sel.ids),cells={...sel.cells}
 for(const id of ids){
  const add=invert?!set.has(id):checked
  if(add)set.add(id);else set.delete(id)
  delete cells[id]
 }
 return {ids:[...set],cells}
}
function selectCells(sel:Choice,ids:number[],cols:string[],append:boolean){
 const cells:Choice["cells"]=append?{...sel.cells}:{}
 for(const id of ids)cells[id]=distinct([...(cells[id]??[]),...cols])
 return {cells,ids:distinct([...(append?sel.ids:[]),...ids])}
}
export function ColumnsDialog({first,close,pref,patch,group}:{first:Hit;close:()=>void;pref:UI;patch:Patch;group?:Group}){
 const key=schema(first)
 const [order,set]=useState(visible(first,pref.columns))
 const sorted=[...order,...first.headers.filter(h=>!order.includes(h))]
 return <Modal title="显示列与列序" close={close}>
  <p>拖动调整顺序。复制和导出使用勾选列，同表头分组共享设置。</p>
  <div className="line">
   <button onClick={()=>set(first.headers)}>恢复默认列</button>
   {!!group&&<button onClick={()=>set(order.filter(h=>!group.empty.includes(h)))}>隐藏全组空列</button>}
  </div>
  {sorted.map((h,i)=><div className="line prefrow" key={h} draggable onDragStart={e=>e.dataTransfer.setData("text/eqs-col",h)} onDragOver={e=>e.preventDefault()} onDrop={e=>{
   const from=e.dataTransfer.getData("text/eqs-col")
   if(!first.headers.includes(from))return
   const next=order.filter(c=>c!==from);next.splice(i,0,from);set(next)
  }}>
   <GripVertical/><Tick label={h} v={order.includes(h)} change={v=>set(v?[...order,h]:order.filter(c=>c!==h))}/>
   <div className="grow"/><small>{order.includes(h)?i+1:"隐藏"}</small>
  </div>)}
  <div className="buttons"><button onClick={close}>取消</button><button className="primary" disabled={!order.length} onClick={()=>{patch({columns:{...pref.columns,[key]:{...pref.columns[key],order}}});close()}}>应用列设置</button></div>
 </Modal>
}
function Filter({apply,query,column,group,close}:{apply:(q:Query)=>void;query:Query;column:string;group:string;close:()=>void}){
 const rest=query.filters??[],prev=rest.find(r=>r.column===column&&r.group===group)
 const [text,set]=useState(prev?.value??""),[exact,toggle]=useState(!!prev?.exact)
 const [type,choose]=useState<Sort["type"]>(query.sort?.type??"auto")
 function save(value:string){
  const filters=rest.filter(r=>r!==prev)
  if(value)filters.push({column,group,exact,value})
  apply({...query,filters});close()
 }
 return <Modal title={"筛选 · "+column} close={close}>
  <p>筛选本组所有页面。其他列条件继续生效。</p>
  <form className="stack" onSubmit={e=>{e.preventDefault();save(text)}}>
   <Text value={text} onChange={set} placeholder="输入筛选值"/>
   <Tick label="整格匹配" v={exact} change={toggle}/>
   <div className="line"><select className="grow" value={type} onChange={e=>choose(e.target.value as Sort["type"])}>
    <option value="auto">自动排序</option><option value="number">数字</option><option value="date">日期</option><option value="text">文本</option>
   </select>{[false,true].map(desc=><button type="button" key={String(desc)} onClick={()=>{apply({...query,sort:{column,type,desc}});close()}}>{desc?"降序":"升序"}</button>)}</div>
   <div className="buttons"><button type="button" onClick={()=>save("")}>清除此列条件</button><button type="submit" className="primary">应用筛选</button></div>
  </form>
 </Modal>
}
function highlighter(query:string){
 const tokens=query.split(/[\s|()"：:]+/).filter(s=>s&&!s.startsWith("-")&&!/^(AND|OR|NOT|file|sheet)$/.test(s))
 .map(s=>s.replace(/^=/,"").slice(0,400)).filter(Boolean).slice(0,20).map(s=>s.replace(/[.*+?^${}()|[\]\\]/g,"\\$&"))
 const re=tokens.length?new RegExp("("+tokens.join("|")+")","gi"):null
 return (s:string)=>re&&s.length<5500?s.split(re).map((p,i)=>i%2?<mark key={i}>{p}</mark>:p):s
}
function heading(group:Group,query?:Query){
 if(query?.groupBy==="union")return "合并总表"
 if(query?.groupBy==="sheet")return group.title
 return group.headers.slice(0,3).join(" · ")+(group.headers.length>3?" …":"")
}
type WithAnchors=Board&{anchors:Record<string,Anchor>}
type Pager={offset:number;move:(next:number)=>void;collapse:()=>void}
export function Results(props:Board){
 const anchors=useRef<Record<string,Anchor>>({})
 const shared={...props,anchors:props.anchors??anchors.current}
 const lists=groups(props.items)
 if(props.groupPage&&props.page){
  const seed=new Map(lists)
  return <>{props.page.groups.map(group=><PagedGroup key={props.page!.queryId+":"+group.key}
   {...shared} group={group} items={seed.get(group.key)??[]}/>)}</>
 }
 return <>{lists.map(([key,list])=><ResultGroup key={key} {...shared} items={list}/>)}</>
}

// Render every group heading, including sheets beyond the first global page.
// Only nearby tables request data. Page changes never reset other groups.
function PagedGroup(p:WithAnchors&{group:Group}){
 const {group}=p
 const [offset,move]=useState(0),[closed,fold]=useState(false)
 const [near,show]=useState(!window.IntersectionObserver)
 const [loaded,store]=useState<{offset:number;items:Hit[]}>()
 const [error,fail]=useState(""),[retry,again]=useState(0)
 const node=useRef<HTMLDivElement>(null)
 const seeded=!offset&&p.items.length===Math.min(group.count,limit)
 const rows=seeded?p.items:loaded?.offset===offset?loaded.items:undefined
 const request=useRef(p.groupPage)
 request.current=p.groupPage
 useEffect(()=>{
  if(!window.IntersectionObserver)return
  const observer=new IntersectionObserver(entries=>show(entries.at(-1)!.isIntersecting),{root:node.current?.closest(".results"),rootMargin:"300px 0px"})
  observer.observe(node.current!)
  return ()=>observer.disconnect()
 },[])
 const previous=useRef(p.fold)
 useEffect(()=>{
  if(previous.current!==p.fold){fold(!!p.fold?.closed);previous.current=p.fold}
 },[p.fold])
 useEffect(()=>{
  if(!near||closed||rows)return
  let live=true
  fail("")
  void request.current!(group.key,offset).then(items=>{
   if(!items.length)throw Error("来源已变化，请刷新查询")
   if(live)store({offset,items})
  }).catch(e=>{if(live)fail(String(e))})
  return ()=>{live=false}
 },[near,closed,offset,retry,group.key,!!rows])
 const title=heading(group,p.query)
 const height=Math.min(group.count-offset,limit)*36+36
 return <div className="paged" ref={node}>
  {rows&&!closed?<ResultGroup key={offset} {...p} items={rows} pager={{offset,move,collapse:()=>fold(true)}}/>:
   <article className="group">
    <header className="line">
     <button className="icon" title={closed?"展开":"折叠"} onClick={()=>fold(!closed)}><ChevronDown className={closed?"closed":""}/></button>
     <FileSpreadsheet className="accent"/><strong className="clip" title={title}>{title}</strong><small>{num(group.count)} 行</small>
    </header>
    {!closed&&<div className="sheet placeholder line" style={{height}}>
     {error?<><span className="error clip" title={error}>{error}</span><button onClick={()=>again(n=>n+1)}>重试</button></>:<small>正在载入本组数据…</small>}
    </div>}
   </article>}
 </div>
}
const status:Record<string,string>={main:"主表",same:"一致",keyOnly:"同键",different:"有差异",empty:"缺主字段",unpaired:"未配对"}
function ResultGroup(p:WithAnchors&{pager?:Pager}){
 const {items,pref,patch,choice,pick,query,compact,anchors}=p
 const first=items[0],g=first.group||schema(first),key=schema(first)
 const config=pref.columns[key]??{},group=p.page?.groups.find(x=>x.key===g)
 const columns=visible(first,pref.columns),count=group?.count??items.length
 const [collapse,fold]=useState(false),[dialog,show]=useState<"columns"|{column:string}>()
 const scroller=useRef<HTMLDivElement>(null),drag=useRef<Range>()
 const [range,draw]=useState<Range>()
 const [width,size]=useState(config.width??{})
 const selected=new Set(choice.ids)
 const token=p.page?.queryId
 const partial=!!p.allIds&&(count>items.length||p.page?.total===null)
 const cached=useRef<{token?:string;promise:Promise<number[]>}>()
 const [members,storeMembers]=useState<{token?:string;ids:number[]}>()
 function allIds(){
  if(!p.allIds)return Promise.resolve(items.map(r=>r.id))
  if(cached.current&&cached.current.token===token)return cached.current.promise
  const promise=p.allIds(g)
  cached.current={token,promise}
  promise.then(ids=>{
   if(cached.current?.promise===promise)storeMembers({token,ids})
  },()=>{if(cached.current?.promise===promise)cached.current=undefined})
  return promise
 }
 const ids=members&&members.token===token?members.ids:undefined
 const shown=items.filter(h=>selected.has(h.id)).length
 // A mixed visible page already proves partial selection. Consult all filtered
 // group IDs only when choices outside this page could change the header.
 const needGroup=partial&&selected.size>shown&&(shown===0||shown===items.length&&selected.size>=count)
 useEffect(()=>{
  if(needGroup&&!ids)void allIds().catch(e=>p.problem(String(e)))
 },[needGroup,token])
 const all=partial?!!ids&&ids.length>0&&ids.every(id=>selected.has(id)):shown===items.length
 const some=shown>0||partial&&!!ids&&ids.some(id=>selected.has(id))
 const highlight=highlighter(query?.query??"")
 const virtual=useVirtualizer({count:items.length,getScrollElement:()=>scroller.current,estimateSize:()=>36,overscan:6})
 const virtualRows=virtual.getVirtualItems()
 const top=virtualRows[0]?.start??0,bottom=virtual.getTotalSize()-(virtualRows.at(-1)?.end??0)
 const close=()=>show(undefined)
 const setWidths=(w:Record<string,number>)=>patch({columns:{...pref.columns,[key]:{...config,width:w}}})
 const exec=(op:()=>Promise<void>)=>{void op().catch(e=>p.problem(String(e)))}
 async function whole(invert=false,col?:string){
  const ids=await allIds()
  if(col){pick(selectCells(choice,ids,[col],false));return}
  pick(toggle(choice,ids,!ids.every(id=>selected.has(id)),invert))
 }
 async function selectRow(hit:Hit,v:boolean,shift:boolean){
  const prev=anchors[g]
  anchors[g]={id:hit.id}
  if(!prev||!shift){pick(toggle(choice,[hit.id],v));return}
  const ids=await allIds(),a=ids.indexOf(prev.id),b=ids.indexOf(hit.id)
  pick(toggle(choice,a<0||b<0?[hit.id]:ids.slice(Math.min(a,b),Math.max(a,b)+1),v))
 }
 function between<T,>(list:T[],a:T,b:T){
  const i=list.indexOf(a),j=list.indexOf(b)
  return i<0||j<0?[b]:list.slice(Math.min(i,j),Math.max(i,j)+1)
 }
 useEffect(()=>{
  const up=()=>{
   const r=drag.current
   if(!r)return
   drag.current=undefined;draw(undefined)
   exec(async()=>{
    let ids=items.map(h=>h.id)
    if(!ids.includes(r.from.id))ids=await allIds()
    const rows=between(ids,r.from.id,r.to.id)
    const cols=between(columns,r.from.column!,r.to.column!)
    pick(selectCells(choice,rows,cols,r.append))
   })
  }
  function move(e:MouseEvent){
   const node=scroller.current
   if(!drag.current||!node)return
   const box=node.getBoundingClientRect()
   const step=(value:number,start:number,end:number)=>value<start+26?-22:value>end-26?22:0
   node.scrollBy(step(e.clientX,box.left,box.right),step(e.clientY,box.top,box.bottom))
  }
  window.addEventListener("mouseup",up);window.addEventListener("mousemove",move)
  return ()=>{window.removeEventListener("mouseup",up);window.removeEventListener("mousemove",move)}
 })
 const drawRows=range?between(items.map(h=>h.id),range.from.id,range.to.id):[]
 const drawCols=range?between(columns,range.from.column!,range.to.column!):[]
 function resize(e:React.MouseEvent,k:string){
  e.preventDefault();e.stopPropagation()
  const start=e.clientX,w=e.currentTarget.parentElement!.getBoundingClientRect().width
  let next=width
  function move(ev:MouseEvent){next={...width,[k]:Math.round(Math.max(90,Math.min(880,w+ev.clientX-start)))};size(next)}
  function end(){window.removeEventListener("mousemove",move);setWidths(next)}
  window.addEventListener("mousemove",move);window.addEventListener("mouseup",end,{once:true})
 }
 function reorder(e:React.DragEvent,name:string){
  const from=e.dataTransfer.getData("text/eqs-col")
  if(!columns.includes(from))return
  const order=columns.filter(c=>c!==from)
  order.splice(columns.indexOf(name),0,from)
  patch({columns:{...pref.columns,[key]:{...config,order}}})
 }
 const source=(h:Hit)=>h.file+" / "+h.sheet+" · "+h.block+" · "+address(h)
 function controls(hit:Hit){
  return <div className="line">
   {p.drop&&<span draggable title="拖动调整顺序" onDragStart={e=>e.dataTransfer.setData("text/eqs-row",String(hit.id))}><GripVertical/></span>}
   <input type="checkbox" aria-label={"选择 "+address(hit)} checked={selected.has(hit.id)} onChange={e=>{const v=e.target.checked,s=(e.nativeEvent as MouseEvent).shiftKey;exec(()=>selectRow(hit,v,s))}}/>
   {p.remove?<button title="移除快照" className="icon" onClick={()=>p.remove!(hit)}><Trash2/></button>:
   <button title={hit.pinned?"已固定":"固定此行"} className={"icon"+(hit.pinned?" accent":"")} onClick={()=>p.pin(hit)}><Pin fill={hit.pinned?"currentColor":"none"}/></button>}
   <span className="clip" title={source(hit)}>{address(hit)}</span>
   {hit.stale&&<span className="warn" title={hit.state}>旧</span>}
   {(hit.meta?.hidden||hit.meta?.hiddenCols?.length>0)&&<span className="warn" title="原表包含隐藏数据">隐</span>}
  </div>
 }
 const drop=(e:React.DragEvent,h:Hit)=>{
  const from=p.items.find(item=>item.id===Number(e.dataTransfer.getData("text/eqs-row")))
  if(from&&from!==h)p.drop?.(from,h)
 }
 const groupTitle=group?heading(group,query):first.headers.slice(0,3).join(" · ")
 const compare=!!(query?.primarySource&&query?.primaryFields?.length)
 const pager=p.pager
 const sourceCol=!p.hideSource&&!compact
 const batch=!!query?.entries
 return <article className="group">
  <header className="line">
   <button className="icon" title={collapse?"展开":"折叠"} onClick={()=>pager?pager.collapse():fold(!collapse)}><ChevronDown className={collapse?"closed":""}/></button>
   <FileSpreadsheet className="accent"/><strong className="clip" title={groupTitle}>{groupTitle}</strong>
   <small>{num(count)} 行</small><div className="grow"/>
   {pager&&count>limit&&<div className="line pager">
    <button className="icon" title="本组上一页" disabled={!pager.offset} onClick={()=>pager.move(Math.max(0,pager.offset-limit))}><ChevronLeft/></button>
    <small>{pager.offset/limit+1} / {Math.ceil(count/limit)}</small>
    <button className="icon" title="本组下一页" disabled={pager.offset+limit>=count} onClick={()=>pager.move(pager.offset+limit)}><ChevronRight/></button>
   </div>}
   <button className="bare" title="反选本组全部页面" onClick={()=>exec(()=>whole(true))}>反选</button>
   <button className="bare" onClick={()=>show("columns")} title="显示列设置"><Columns3/>{columns.length}/{first.headers.length} 列</button>
  </header>
  {!collapse&&(p.cards?<div className="cards">{items.map(hit=><section key={hit.id} onDragOver={e=>e.preventDefault()} onDrop={e=>drop(e,hit)} onDoubleClick={()=>p.open(hit)}>
    <div className="line">{controls(hit)}<button className="icon" title="查看详情" onClick={()=>p.detail(hit)}><PanelRightOpen/></button></div>
    <small>{source(hit)}</small>
    {columns.filter(n=>getValue(hit,n)).map(n=><p key={n}>{n}　{getValue(hit,n)}</p>)}
    {hit.note&&<p className="warn">{hit.note}</p>}
  </section>)}</div>:<div ref={scroller} className="sheet">
   <table>
    <thead><tr>
     <th className="lead"><input type="checkbox" aria-label="全选本组所有页面" checked={all} ref={node=>{if(node)node.indeterminate=some&&!all}} onChange={()=>exec(()=>whole())}/>原表位置</th>
     {compare&&<th>对照</th>}
     {sourceCol&&<th>来源文件 / 工作表 · 表块</th>}{batch&&<th>命中关键词</th>}{p.remove&&<th>备注</th>}
     {compact?<><th>来源文件</th><th>工作表 · 表块</th><th>命中摘要</th></>:columns.map(name=>{
      const sorted=query?.sort?.column===name,active=query?.filters?.some(r=>r.column===name&&r.group===g)
      const w=width[name]??config.width?.[name]
      return <th key={name} style={{minWidth:w,maxWidth:w}} draggable onDragStart={e=>e.dataTransfer.setData("text/eqs-col",name)} onDragOver={e=>e.preventDefault()} onDrop={e=>reorder(e,name)}>
       <div className="line">
        <button className="handle icon" title={"选择整列 "+name} onClick={()=>exec(()=>whole(false,name))}><GripVertical/></button>
        {query?.primaryFields?.includes(name)&&<KeyRound className="accent" aria-label="主字段"/>}
        <span className="clip grow" title={name}>{name}</span>
        {query&&<><button className={"icon"+(sorted?" accent":"")} title={"排序 "+name} onClick={()=>p.change?.({...query,sort:{column:name,type:query.sort?.type??"auto",desc:sorted?!query.sort?.desc:false}})}>
         {sorted?(query.sort?.desc?<ArrowDown/>:<ArrowUp/>):<ArrowUpDown/>}</button>
        <button title={"筛选 "+name} className={"icon"+(active?" accent":"")} onClick={()=>show({column:name})}><ListFilter/></button></>}
       </div>
       <span className="resizer" onMouseDown={e=>resize(e,name)} onDragStart={e=>e.preventDefault()}/>
      </th>
     })}
     <th className="trail">详情</th>
    </tr></thead>
    <tbody>
     {top>0&&<tr style={{height:top}}/>}
     {virtualRows.map(v=>{
      const hit=items[v.index],cells=choice.cells[hit.id]
      return <tr key={hit.id} data-index={v.index} onDoubleClick={()=>p.open(hit)} onDragOver={e=>e.preventDefault()} onDrop={e=>drop(e,hit)}
       className={selected.has(hit.id)&&!cells?"picked":""}>
       <td className="lead" onDoubleClick={e=>e.stopPropagation()}>{controls(hit)}</td>
       {compare&&<td className="compare-cell" onClick={()=>p.detail(hit)}>
        <span className={hit.meta?.primaryMatch} title={hit.meta?.differentColumns?.join("、")||"查看记录详情"}>{status[hit.meta?.primaryMatch]??"—"}</span>
       </td>}
       {sourceCol&&<td className="origin" title={hit.path+" · "+source(hit)}>{hit.file} / {hit.sheet} · {hit.block}</td>}
       {batch&&<td title={hit.matchedKeywords.join("、")}>{hit.matchedKeywords.join("、")}</td>}
       {p.remove&&<td onClick={()=>p.detail(hit)} title="编辑备注">{hit.note||"添加备注"}</td>}
       {compact?<><td onClick={()=>p.detail(hit)}>{hit.file}</td><td onClick={()=>p.detail(hit)}>{hit.sheet} · {hit.block}</td><td onClick={()=>p.detail(hit)} className="digest">{(hit.matchedColumns.length?hit.matchedColumns:columns).map(c=><span key={c}>{c}　{highlight(getValue(hit,c))}　</span>)}</td></>:
       columns.map(name=>{
        const different=compare&&hit.meta?.differentColumns?.includes(name)
        const val=getValue(hit,name),marked=cells?.includes(name)||(drawRows.includes(hit.id)&&drawCols.includes(name))
        const i=hit.headers.indexOf(name),hidden=hit.meta?.hiddenCols?.includes(i),inherited=hit.meta?.inherited?.includes(i),masked=p.area==="collection"&&hit.projection?.length&&!hit.projection.includes(name)
        const tag=hidden?"原表隐藏列　":inherited?"合并单元格继承值　":masked?"未收集此列　":""
        const w=width[name]??config.width?.[name]
        return <td key={name} className={"cell"+(different?" conflict":"")+(marked?" marked":"")+(tag?" annotated":"")+(hit.matchedColumns?.includes(name)?" matched":"")} title={(different?"主表值　"+(hit.meta.primaryValues?.[name]||"（空）")+"\n当前值　":"")+tag+val} style={{minWidth:w,maxWidth:w}}
         onMouseDown={e=>{
          if(e.button!==0)return
          e.preventDefault();(document.activeElement as HTMLElement)?.blur()
          const to={id:hit.id,column:name},from=e.shiftKey&&anchors[g]?.column?anchors[g]:to
          anchors[g]=from;drag.current={from,to,append:e.ctrlKey||e.metaKey};draw(drag.current)
         }}
         onMouseEnter={()=>{if(drag.current){drag.current={...drag.current,to:{id:hit.id,column:name}};draw(drag.current)}}}
        >{highlight(val)}</td>
       })}
       <td className="trail" onDoubleClick={e=>e.stopPropagation()}>
        <div className="line">
        {p.area==="result"&&<button className="icon" title="加入收集" onClick={()=>p.collect(hit)}><FolderPlus/></button>}
        <button className="icon" title="查看详情" onClick={()=>p.detail(hit)}><PanelRightOpen/></button>
        </div>
       </td>
      </tr>
     })}
     {bottom>0&&<tr style={{height:bottom}}/>}
    </tbody>
   </table>
  </div>)}
  {dialog==="columns"&&<ColumnsDialog {...{first,close,pref,patch,group}}/>}
  {dialog&&dialog!=="columns"&&query&&p.change&&<Filter query={query} group={g} column={dialog.column} apply={p.change} close={close}/>}
 </article>
}
