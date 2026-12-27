import {useState,useEffect,useLayoutEffect,useRef,useMemo} from "react"
import {useVirtualizer} from "@tanstack/react-virtual"
import {ArrowLeftToLine,ChevronLeft,ChevronRight,KeyRound,ArrowUpDown,ArrowDown,ArrowUp,ChevronDown,Columns3,FileSpreadsheet,ListFilter,Pin,PanelRightOpen,GripVertical,PanelBottom,Trash2,FolderPlus} from "lucide-react"
import {sheetLabel,isSplitSource,address,limit,groups,visible,resultColumns,schema,num,getValue,type Group,type Page,type Query,type Hit,type Patch,type UI,type Choice,type Area} from "./data"
import {toggleRows,selectCells,rowCheck,groupCheck} from "./selectionState"
import {Modal} from "./Chrome"
import {ColumnPicker,Filter} from "./ColumnFilter"
import {pickedRule} from "./columnValues"
import {SourceHint,type Origin} from "./ResultSource"
import {ColumnsDialog,moveColumn} from "./ResultColumns"
import {ColumnSizer,fitWidth} from "./ColumnSizer"
import {useColumnDrag} from "./ColumnDrag"
import {ArrowLeft,ArrowRight,MoveHorizontal,RotateCcw,Expand,Copy,ClipboardCopy,EyeOff,FileUp,FilterX,FolderOpen,TableColumnsSplit} from "lucide-react"
import {copyText,copyTable,snapshotDelivery,clearChoice} from "./data"
import {useTableMenu,type Action} from "./TableMenu"
import {useResultClick} from "./useResultClick"
import {useSheetEdges} from "./useSheetEdges"
import "./Results.css"
export {ColumnsDialog}

export interface Board{
 linkedScroll?:Map<string,number>
 fold?:{closed:boolean};groupPage?:(group:string,offset:number,size:number)=>Promise<Hit[]>
 anchors?:Record<string,Anchor>
 area:Area;pref:UI;patch:Patch;items:Hit[];choice:Choice;pick:(sel:Choice)=>void
 query?:Query;change?:(q:Query)=>void;page?:Page;compact?:boolean;cards?:boolean;hideSource?:boolean
 detail:(r:Hit)=>void;open:(r:Hit)=>void;pin:(r:Hit)=>void;collect:(r:Hit)=>void
 drop?:(hit:Hit,before:Hit)=>void;remove?:(r:Hit)=>void
 allIds?:(group:string)=>Promise<number[]>;problem:(s:string)=>void;notify:(s:string)=>void
}
type Anchor={id:number;column?:string}
type Range={from:Anchor;to:Anchor;append:boolean}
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
type WithAnchors=Board&{anchors:Record<string,Anchor>;selected:Set<number>}
type Pager={offset:number;size:number;position:{x:number;y:number};move:(next:number)=>void;collapse:()=>void}
export function Results(props:Board){
 const anchors=useRef<Record<string,Anchor>>({})
 const selected=useMemo(()=>new Set(props.choice.ids),[props.choice.ids])
 const shared={...props,selected,anchors:props.anchors??anchors.current}
 const lists=useMemo(()=>groups(props.items),[props.items])
 if(props.groupPage&&props.page){
  const seed=new Map(lists)
  return <>{props.page.groups.map(group=><PagedGroup key={props.page!.queryId+":"+group.key}
   {...shared} group={group} items={seed.get(group.key)??[]}/>)}</>
 }
 return <>{lists.map(([key,list])=><ResultGroup key={key} {...shared} items={list}/>)}</>
}

// A quick scroll can put many groups into the observer queue at once. Keep
// the cap across query changes, and cancel pending work as groups leave.
const queue=new Set<()=>Promise<void>>()
let running=0
function drain(){
 while(running<2&&queue.size){
  const job=queue.values().next().value!
  queue.delete(job)
  running++
  void job().finally(()=>{running--;drain()})
 }
}
function groupSource(items:Hit[],query?:Query,count=items.length):Origin|undefined{
 const first=items[0]
 if(!first)return
 // Never label a merged group from just the currently loaded page.
 if(query?.groupBy!=="sheet"&&(count!==items.length||!items.every(h=>h.path===first.path&&h.sheet===first.sheet&&h.block===first.block)))return
 const {file,path,sheet,block}=first
 return {file,path,sheet,block}
}
function GroupTitle({title,source}:{title:string;source?:Origin}){
 return <strong className="clip" title={source?undefined:title}>{source?<SourceHint item={source}>{title}</SourceHint>:title}</strong>
}

// Render every group heading, including sheets beyond the first global page.
// Only nearby tables request data. Page changes never reset other groups.
function PagedGroup(p:WithAnchors&{group:Group}){
 const {group}=p
 const [offset,move]=useState(0),[closed,fold]=useState(!!p.fold?.closed)
 const size=Math.max(1,Math.min(limit,Math.floor(20000/Math.max(1,group.headers.length))))
 const position=useRef({x:0,y:0})
 const [near,show]=useState(!window.IntersectionObserver)
 const [loaded,store]=useState<{offset:number;items:Hit[]}>()
 const [error,fail]=useState(""),[retry,again]=useState(0)
 const node=useRef<HTMLDivElement>(null)
 const seeded=!offset&&p.items.length>=Math.min(group.count,size)
 const rows=seeded?p.items.slice(0,size):loaded?.offset===offset?loaded.items:undefined
 const origin=useRef<Origin>()
 if(rows)origin.current=groupSource(rows,p.query,group.count)
 const request=useRef(p.groupPage)
 request.current=p.groupPage
 useEffect(()=>{
  if(!window.IntersectionObserver)return
  const observer=new IntersectionObserver(entries=>show(entries.at(-1)!.isIntersecting),{root:node.current?.closest(".results"),rootMargin:"150px 0px"})
  observer.observe(node.current!)
  return ()=>observer.disconnect()
 },[])
 const previous=useRef(p.fold)
 useEffect(()=>{
  if(previous.current!==p.fold){fold(!!p.fold?.closed);previous.current=p.fold}
 },[p.fold])
 useEffect(()=>{
  if(!near||closed||seeded){store(undefined);return}
  if(rows)return
  let live=true
  fail("")
  const job=async()=>{
   try{
    const items=await request.current!(group.key,offset,size)
    if(!items.length)throw Error("来源已变化，请刷新查询")
    if(live)store({offset,items})
   }catch(e){if(live)fail(String(e))}
  }
  queue.add(job)
  drain()
  return ()=>{live=false;queue.delete(job)}
 },[near,closed,offset,retry,group.key,size,seeded,!!rows])
 const title=heading(group,p.query)
 const height=Math.min(group.count-offset,size)*36+36
 return <div className="paged" ref={node}>
  {near&&rows&&!closed?<ResultGroup key={offset} {...p} items={rows}
   pager={{offset,size,position:position.current,move:next=>{position.current={x:position.current.x,y:0};move(next)},collapse:()=>fold(true)}}/>:
   <article className="group">
    <header className="line">
     <button className="icon" title={closed?"展开":"折叠"} onClick={()=>fold(!closed)}><ChevronDown className={closed?"closed":""}/></button>
     <FileSpreadsheet className="accent"/><GroupTitle title={title} source={origin.current}/><small>{num(group.count)} 行</small>
    </header>
    {!closed&&<div className="sheet placeholder line" style={{height}}>
     {error?<><span className="error clip" title={error}>{error}</span><button onClick={()=>again(n=>n+1)}>重试</button></>:<small>正在载入本组数据…</small>}
    </div>}
   </article>}
 </div>
}
const status:Record<string,string>={main:"主表",same:"一致",keyOnly:"同键",different:"有差异",empty:"缺主字段",unpaired:"未配对"}
function ResultGroup(p:WithAnchors&{pager?:Pager}){
 const {items,pref,patch,choice,pick,query,compact,anchors,selected}=p
 const first=items[0],g=first.group||schema(first),key=schema(first)
 const config=pref.columns[key]??{},group=p.page?.groups.find(x=>x.key===g)
 const columns=useMemo(()=>resultColumns(first,pref,query,group),[first,pref.columns,pref.lookupHideEmpty,query,group])
 const count=group?.count??items.length
 const [collapse,fold]=useState(false),[dialog,show]=useState<"columns"|"picker"|{column:string}>()
 const scroller=useRef<HTMLDivElement>(null),drag=useRef<Range>()
 const [range,draw]=useState<Range>()
 const [fullText,preview]=useState<{name:string;value:string}>()
 const [expandedCopy,confirmCopy]=useState<{hit:Hit;extra:string[];columns:string[]}>()
 const [previewWidth,size]=useState<Record<string,number>>()
 const width=previewWidth??config.width
 const token=p.page?.queryId
 const menu=useTableMenu(token??columns)
 const single=useResultClick(token,p.notify,p.problem)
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
 const state=useMemo(()=>{
  if(!partial)return groupCheck(items.map(h=>h.id),selected,choice.cells)
  return ids?groupCheck(ids,selected,choice.cells):shown?"mixed":false
 },[partial,items,ids,selected,choice.cells,shown])
 const highlight=highlighter(query?.query??"")
 const virtual=useVirtualizer({count:items.length,getScrollElement:()=>scroller.current,estimateSize:()=>36,overscan:6})
 // For wide sheets bound the DOM in both directions. The fixed leading
 // columns are covered by horizontal overscan. Gaps preserve scroll width.
 const wide=!compact&&!p.cards&&columns.length>64
 const cellWidth=(name:string)=>typeof width?.[name]==="number"?width[name]:wide?168:undefined
 const horizontal=useVirtualizer({horizontal:true,enabled:wide,count:columns.length,
  getScrollElement:()=>scroller.current,estimateSize:i=>cellWidth(columns[i])??168,overscan:8})
 useLayoutEffect(()=>{if(wide)horizontal.measure()},[width,wide,columns])
 const slice=horizontal.getVirtualItems()
 const displayed=wide?slice.map(c=>columns[c.index]):columns
 const leftGap=wide?slice[0]?.start??0:0
 const rightGap=wide?horizontal.getTotalSize()-(slice.at(-1)?.end??0):0
 const indexes=useMemo(()=>new Map(first.headers.map((h,i)=>[h,i])),[first.headers])
 const compactFields=useMemo(()=>compact?new Set(columns):undefined,[compact,columns])
 function cellIndex(hit:Hit,name:string){
  const i=indexes.get(name)!
  return hit.headers[i]===name?i:hit.headers.indexOf(name)
 }
 function digest(hit:Hit){
  // A compact summary is truncated by the cell. Keep all values in the
  // detail drawer without mounting thousands of invisible spans.
  const fields=hit.matchedColumns.length?hit.matchedColumns.filter(c=>compactFields?.has(c)):columns
  const preview=[]
  for(const name of fields.length?fields:columns){
   const value=hit.values[cellIndex(hit,name)]
   if(!value?.trim())continue
   if(preview.length===8){preview.push("…");break}
   preview.push(<span key={name} data-field={name}>{name}　{highlight(value)}　</span>)
  }
  return preview
 }
 const virtualRows=virtual.getVirtualItems()
 const top=virtualRows[0]?.start??0,bottom=virtual.getTotalSize()-(virtualRows.at(-1)?.end??0)
 const position=p.pager?.position
 const linkKey=JSON.stringify([g,key,first.fileId,first.sheet,first.block,compact])
 const memory=p.linkedScroll
 useLayoutEffect(()=>{
  const el=scroller.current
  if(!memory||!el)return
  el.scrollTo(memory.get(linkKey)??0,position?.y??0)
  const remember=()=>memory.set(linkKey,el.scrollLeft)
  el.addEventListener("scroll",remember)
  return ()=>{remember();el.removeEventListener("scroll",remember)}
 },[memory,linkKey,token,collapse,position])
 useSheetEdges(scroller,collapse||!!compact||!!p.cards,top,bottom,leftGap,rightGap,columns,width)
 function navigate(e:React.KeyboardEvent<HTMLDivElement>){
  if(e.altKey||e.ctrlKey||e.metaKey||e.nativeEvent.isComposing)return
  const cell=(e.target as HTMLElement).closest<HTMLElement>("td.cell,td.lead")
  const el=scroller.current
  if(!el||!cell||!(e.target as HTMLElement).matches("input[type=checkbox],td.cell"))return
  let row=Number(cell.closest("tr")?.dataset.index)
  let col=columns.indexOf(cell.dataset.field??"")
  switch(e.key){
   case "ArrowDown":row++;break
   case "ArrowUp":row--;break
   case "ArrowRight":if(!compact)col++;break
   case "ArrowLeft":col--;break
   case " ":
    if(col>=0){e.preventDefault();exec(()=>selectRow(items[row],rowCheck(items[row].id,selected,choice.cells)!==true,e.shiftKey))}
    return
   case "Enter":
    if(col>=0){e.preventDefault();preview({name:columns[col],value:getValue(items[row],columns[col])})}
    return
   default:return
  }
  if(row<0||row>=items.length||col< -1||col>=columns.length)return
  e.preventDefault()
  const target=()=>el.querySelector<HTMLElement>('tr[data-index="'+row+'"] '+(col<0?".lead input":'td[data-field="'+CSS.escape(columns[col])+'"]'))
  const activate=()=>{
   const next=target()
   if(!next)return false
   next.focus({preventScroll:true})
   const box=next.getBoundingClientRect(), lead=el.querySelector("th.lead")!.getBoundingClientRect(), trail=el.querySelector("th.trail")!.getBoundingClientRect()
   if(col>=0)el.scrollLeft+=box.left<lead.right||box.width>trail.left-lead.right?box.left-lead.right:Math.max(0,box.right-trail.left)
   el.scrollTop+=box.top<lead.bottom?box.top-lead.bottom:Math.max(0,box.bottom-el.getBoundingClientRect().top-el.clientHeight)
   return true
  }
  if(!activate()){
   virtual.scrollToIndex(row,{align:"auto"})
   if(wide&&col>=0)horizontal.scrollToIndex(col,{align:"center"})
   requestAnimationFrame(()=>{if(el.isConnected&&el.contains(document.activeElement))activate()})
  }
 }
 useLayoutEffect(()=>{
  const el=scroller.current
  if(memory||!position||!el)return
  el.scrollTo(position.x,position.y)
  return ()=>{position.x=el.scrollLeft;position.y=el.scrollTop}
 },[position,memory])
 const close=()=>show(undefined)
 const setWidths=(w:Record<string,number>)=>patch({columns:{...pref.columns,[key]:{...config,width:w}}})
 const exec=(op:()=>Promise<void>)=>{void op().catch(e=>p.problem(String(e)))}
 async function whole(invert=false,col?:string){
  const ids=await allIds()
  if(col){pick(selectCells(choice,ids,[col],false));return}
  pick(toggleRows(choice,ids,groupCheck(ids,selected,choice.cells)!==true,invert))
 }
 async function selectRow(hit:Hit,v:boolean,shift:boolean){
  const prev=anchors[g]
  anchors[g]={id:hit.id}
  if(!prev||!shift){pick(toggleRows(choice,[hit.id],v));return}
  const ids=await allIds(),a=ids.indexOf(prev.id),b=ids.indexOf(hit.id)
  pick(toggleRows(choice,a<0||b<0?[hit.id]:ids.slice(Math.min(a,b),Math.max(a,b)+1),v))
 }
 function between<T,>(list:T[],a:T,b:T){
  const i=list.indexOf(a),j=list.indexOf(b)
  return i<0||j<0?[b]:list.slice(Math.min(i,j),Math.max(i,j)+1)
 }
 useEffect(()=>{
  const up=(e:MouseEvent)=>{
   if(e.button!==0)return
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
  function cancel(){if(drag.current){drag.current=undefined;draw(undefined)}}
  window.addEventListener("blur",cancel)
  window.addEventListener("mouseup",up);window.addEventListener("mousemove",move)
  return ()=>{window.removeEventListener("blur",cancel);window.removeEventListener("mouseup",up);window.removeEventListener("mousemove",move)}
 })
 const drawRows=range?between(items.map(h=>h.id),range.from.id,range.to.id):[]
 const drawCols=range?between(columns,range.from.column!,range.to.column!):[]
 function applyWidth(name:string,w?:number){
  const el=scroller.current
  const th=el?.querySelector<HTMLElement>('th[data-field="'+CSS.escape(name)+'"]')
  const lead=el?.querySelector("th.lead")
  if(el&&th&&lead)el.scrollLeft+=Math.min(0,th.getBoundingClientRect().left-lead.getBoundingClientRect().right)
  if(w!==undefined)return setWidths({...config.width,[name]:w})
  const next={...config.width}
  delete next[name]
  setWidths(next)
 }
 function fitColumn(name:string){
  const w=fitWidth(name,items.map(hit=>hit.values[cellIndex(hit,name)]),112)
  applyWidth(name,w)
 }
 function toStart(){if(scroller.current)scroller.current.scrollLeft=0}
 function revealNextColumn(direction:1|-1){
  const el=scroller.current
  if(!el)return
  const start=el.querySelector("th.lead")!.getBoundingClientRect().right
  const end=el.querySelector("th.trail")!.getBoundingClientRect().left
  const cells=Array.from(el.querySelectorAll("thead th:not(.lead,.trail,.rc-gap)"),th=>th.getBoundingClientRect())
  const next=direction===1?cells.find(box=>box.right>end+1):cells.reverse().find(box=>box.left<start-1)
  const distance=next?(direction===1?next.right-end:start-next.left):el.clientWidth
  el.scrollLeft+=direction*Math.min(Math.max(60,end-start),Math.ceil(distance))
 }
 function reorder(from:string,to?:string){
  if(!columns.includes(from)||from===to)return
  const full=visible(first,pref.columns)
  const order=moveColumn(full,from,to?full.indexOf(to):0)
  patch({columns:{...pref.columns,[key]:{...config,order}}})
  if(!to)toStart()
 }
 const grip=useColumnDrag(scroller,columns,reorder,name=>exec(()=>whole(false,name)))
 const source=(h:Hit)=>h.file+" / "+sheetLabel(h)+" · "+address(h)
 function controls(hit:Hit){
  const check=rowCheck(hit.id,selected,choice.cells)
  return <div className="line">
   {p.drop&&<span draggable title="拖动调整顺序" onDragStart={e=>e.dataTransfer.setData("text/eqs-row",String(hit.id))}><GripVertical/></span>}
   <input type="checkbox" aria-label={"选择 "+address(hit)} checked={check===true} ref={node=>{if(node)node.indeterminate=check==="mixed"}}
    onChange={e=>{const v=e.target.checked,s=(e.nativeEvent as MouseEvent).shiftKey;exec(()=>selectRow(hit,v,s))}}/>
   {p.remove?<button title="移除快照" className="icon" onClick={()=>p.remove!(hit)}><Trash2/></button>:
   <button title={hit.pinned?"已固定":"固定此行"} className={"icon"+(hit.pinned?" accent":"")} onClick={()=>p.pin(hit)}><Pin fill={hit.pinned?"currentColor":"none"}/></button>}
   <SourceHint item={hit}>{address(hit)}</SourceHint>
   {hit.meta?.supplemented&&<strong className="accent" title="按相同主字段补入，未直接命中关键词">补入</strong>}
   {hit.stale&&<span className="warn" title={hit.state}>旧</span>}
   {(hit.meta?.hidden||hit.meta?.hiddenCols?.length>0)&&<span className="warn" title="原表包含隐藏数据">隐</span>}
  </div>
 }
 const drop=(e:React.DragEvent,h:Hit)=>{
  e.preventDefault()
  if(!p.drop||!e.dataTransfer.types.includes("text/eqs-row"))return
  const from=p.items.find(item=>item.id===Number(e.dataTransfer.getData("text/eqs-row")))
  if(from&&from!==h)p.drop?.(from,h)
 }
 function clickValue(e:React.MouseEvent){
  if(p.area!=="result")return
  const target=(e.target as HTMLElement).closest<HTMLElement>("td[data-field],.digest [data-field],td[data-keywords]")
  if(!target)return
  const hit=items[Number(target.closest("tr")?.dataset.index)]
  if(hit)single.click(e,target.dataset.field===undefined?hit.matchedKeywords.join("、"):hit.values[cellIndex(hit,target.dataset.field)]??"")
 }
 function copyRow(hit:Hit,headers:string[]){
  exec(async()=>{
   await copyTable({headers,rows:[headers.map(h=>hit.values[cellIndex(hit,h)]??"")]},"excel",false)
   p.notify("已按显示顺序复制此行 "+num(headers.length)+" 列")
  })
 }
 function context(e:React.MouseEvent){
  const node=e.target as HTMLElement
  if(node.closest("input,textarea,select,.resizer,td button"))return
  const cell=node.closest<HTMLElement>("td,th")
  if(!cell||cell.hasAttribute("aria-hidden"))return
  const name=node.closest<HTMLElement>("[data-field]")?.dataset.field
  const hit=items[Number(cell.closest("tr")?.dataset.index)]
  const copy=(value:string,label:string)=>exec(async()=>{await copyText(value);p.notify(label)})
  const filters:Action[]=[]
  if(name&&query&&p.change){
   const other=(query.filters??[]).filter(r=>r.column!==name||r.group!==g)
   if(hit){
    const value=getValue(hit,name)
    const missing=!(hit.meta?.originalHeaders??hit.headers).includes(name)||!!(query.visibleOnly&&hit.meta?.hiddenCols?.includes(hit.headers.indexOf(name)))
    const criterion=missing||!value.trim()?pickedRule(g,name,missing?[]:[""],missing):{group:g,column:name,exact:true,value}
    filters.push({label:missing?(query.visibleOnly?"仅看缺列或隐藏":"仅看缺列"):value.trim()?"仅看此值":"仅看空白",icon:ListFilter,run:()=>p.change!({...query,filters:[...other,criterion]})})
   }
   filters.push({label:"筛选此列…",icon:ListFilter,run:()=>show({column:name})})
   if(other.length!==(query.filters?.length??0))
    filters.push({label:"清除此列筛选",icon:FilterX,run:()=>p.change!({...query,filters:other})})
  }
  if(!hit){
   if(!name)return
   const i=columns.indexOf(name)
   const sort=(desc:boolean)=>p.change?.({...query!,sort:{column:name,desc,type:query?.sort?.type??"auto"}})
   menu.open(e,name,[
    {label:"复制列名",icon:Copy,run:()=>copy(name,"已复制列名")},
    {label:"选择整列",icon:TableColumnsSplit,run:()=>exec(()=>whole(false,name))}
   ],query?[{label:"升序",icon:ArrowUp,run:()=>sort(false)},{label:"降序",icon:ArrowDown,run:()=>sort(true)},...filters]:[],[
    {label:"适应本页内容",icon:MoveHorizontal,run:()=>fitColumn(name)},
    {label:"恢复默认列宽",icon:RotateCcw,disabled:!Object.hasOwn(config.width??{},name),run:()=>applyWidth(name)}
   ],[
    {label:"移至首列",icon:ArrowLeftToLine,disabled:i===0,run:()=>reorder(name)},
    {label:"向左移",icon:ArrowLeft,disabled:i===0,run:()=>reorder(name,columns[i-1])},
    {label:"向右移",icon:ArrowRight,disabled:i===columns.length-1,run:()=>reorder(name,columns[i+1])},
    {label:"隐藏此列",icon:EyeOff,disabled:columns.length<=1,run:()=>{
     const order=visible(first,pref.columns).filter(c=>c!==name)
     patch({columns:{...pref.columns,[key]:{...config,order}}})
    }},
    {label:"显示列设置…",icon:Columns3,run:()=>show("columns")}
   ])
   return
  }
  const value=name?getValue(hit,name):cell.hasAttribute("data-keywords")?hit.matchedKeywords.join("、"):undefined
  const clipboard:Action[]=[]
  if(value!==undefined)clipboard.push({label:"复制单元格",icon:Copy,disabled:!value.trim(),run:()=>copy(value,"已复制单元格")})
  if(p.area==="result"){
   clipboard.push({label:"复制此行",icon:ClipboardCopy,disabled:!columns.length,run:()=>copyRow(hit,columns)})
  }else{
   const {rows,warning}=snapshotDelivery([hit],clearChoice(),pref.columns,true,p.area)
   const fields=rows[0]?.headers??[]
   const saved=new Set(hit.projection?.length?hit.projection:columns)
   const extra=columns.filter(name=>!saved.has(name))
   clipboard.push({label:p.area==="collection"?"复制此行已收集字段":"复制此行已固定字段",icon:ClipboardCopy,
    disabled:!fields.length||warning?.blocked,run:()=>copyRow(hit,fields)})
   if(warning?.restore)clipboard.push({label:warning.restore.label,icon:RotateCcw,run:()=>{
    patch({columns:warning.restore!.columns});p.notify("列已恢复，请核对后重新复制")
   }})
   if(extra.length)clipboard.push({label:"复制全部显示列",icon:TableColumnsSplit,run:()=>confirmCopy({hit,extra,columns})})
  }
  if(value)clipboard.push({label:"查看完整内容",icon:Expand,run:()=>preview({name:name??"命中关键词",value})})
  const actions:Action[]=[{label:"查看详情",icon:PanelRightOpen,run:()=>p.detail(hit)}]
  if(p.area==="result")actions.push(
   {label:hit.pinned?"已固定":"固定此行",icon:Pin,disabled:hit.pinned,run:()=>p.pin(hit)},
   {label:"加入收集",icon:FolderPlus,run:()=>p.collect(hit)})
  menu.open(e,(name?name+" · ":"")+(isSplitSource(hit)?address(hit):"第 "+hit.row+" 行"),clipboard,filters,actions,[
   {label:"打开原表",icon:FileUp,disabled:isSplitSource(hit),run:()=>p.open(hit)},
   {label:"复制来源路径",icon:FolderOpen,run:()=>copy(hit.path,"已复制来源路径")}
  ])
 }
 const groupTitle=group?heading(group,query):first.headers.slice(0,3).join(" · ")
 const compare=!!(query?.primarySource&&query?.primaryFields?.length)
 const pager=p.pager
 const sourceCol=!p.hideSource&&!compact
 const batch=!!query?.entries
 return <article className="group">
  <header className="line">
   <button className="icon" title={collapse?"展开":"折叠"} onClick={()=>pager?pager.collapse():fold(!collapse)}><ChevronDown className={collapse?"closed":""}/></button>
   <FileSpreadsheet className="accent"/><GroupTitle title={groupTitle} source={groupSource(items,query,count)}/>
   <small>{num(count)} 行</small><div className="grow"/>
   {pager&&count>pager.size&&<div className="line pager">
    <button className="icon" title="本组上一页" disabled={!pager.offset} onClick={()=>pager.move(Math.max(0,pager.offset-pager.size))}><ChevronLeft/></button>
    <small>{pager.offset/pager.size+1} / {Math.ceil(count/pager.size)}</small>
    <button className="icon" title="本组下一页" disabled={pager.offset+pager.size>=count} onClick={()=>pager.move(pager.offset+pager.size)}><ChevronRight/></button>
   </div>}
   <button className="bare" title="反选本组全部页面" onClick={()=>exec(()=>whole(true))}>反选</button>
   {query&&p.change&&<button className="bare" title="从本组显示列中选择筛选字段" aria-label={"选择筛选列 "+groupTitle} onClick={()=>show("picker")}><ListFilter/>筛选</button>}
   <button className="bare" onClick={()=>show("columns")} title="显示列设置"><Columns3/>{columns.length}/{first.headers.length} 列</button>
  </header>
  {!collapse&&(p.cards?<div className="cards">{items.map(hit=><section key={hit.id} onDragOver={e=>e.preventDefault()} onDrop={e=>drop(e,hit)} onDoubleClick={()=>p.open(hit)}>
    <div className="line">{controls(hit)}<button className="icon" title="查看详情" onClick={()=>p.detail(hit)}><PanelRightOpen/></button></div>
    <small><SourceHint item={hit}>{source(hit)}</SourceHint></small>
    {columns.filter(n=>getValue(hit,n)).map(n=><p key={n}>{n}　{getValue(hit,n)}</p>)}
    {hit.note&&<p className="warn">{hit.note}</p>}
  </section>)}</div>:<div ref={scroller} className="sheet" onFocusCapture={e=>{
     if(!e.target.matches("th[data-field] button:focus-visible"))return
     const r=e.target.getBoundingClientRect()
     const left=e.currentTarget.querySelector("th.lead")!.getBoundingClientRect().right+3
     const right=e.currentTarget.querySelector("th.trail")!.getBoundingClientRect().left-3
     if(left<right)e.currentTarget.scrollLeft+=r.left<left?r.left-left:r.right>right?r.right-right:0
    }} onKeyDown={navigate} onContextMenu={context}
    onMouseDownCapture={()=>{single.moved.current=false}} onClick={clickValue}>
   <table className={!compact&&width&&Object.keys(width).length?"rc-sized":undefined}>
    <thead><tr>
     <th className="lead"><input type="checkbox" aria-label="全选本组所有页面" checked={state===true} ref={node=>{if(node)node.indeterminate=state==="mixed"}} onChange={()=>exec(()=>whole())}/>原表位置<button type="button" className="rc-prev" title="向左查看被遮挡的列" aria-label="向左查看被遮挡的列" onClick={()=>revealNextColumn(-1)}>‹</button></th>
     {compare&&<th>对照</th>}
     {sourceCol&&<th>来源文件 / 工作表 · 表块</th>}{batch&&<th>命中关键词</th>}{p.remove&&<th>备注</th>}
     {leftGap>0&&<th aria-hidden className="rc-gap" style={{minWidth:leftGap}}/>}
     {compact?<><th>来源文件</th><th>工作表 · 表块</th><th>命中摘要</th></>:displayed.map(name=>{
      const sorted=query?.sort?.column===name,active=query?.filters?.some(r=>r.column===name&&r.group===g)
      const w=cellWidth(name)
      return <th key={name} style={{width:w,minWidth:w,maxWidth:w}} data-field={name}>
       <div className="line">
        <button className="handle icon" {...grip(name)}><GripVertical/></button>
        {query?.primaryFields?.includes(name)&&<KeyRound className="accent" aria-label="主字段"/>}
        {columns[0]===name?<span {...grip(name,()=>{})} aria-label={name} className="rc-label clip grow" title={name+" · 拖动调整列序"}>{name}</span>:
         <button {...grip(name,()=>reorder(name))} aria-label={"移至首列 "+name} className="rc-first grow" title={"移至首列 "+name}>
          <span className="clip">{name}</span><ArrowLeftToLine/>
         </button>}
        {query&&<><button className={"icon"+(sorted?" accent":"")} title={"排序 "+name} onClick={()=>p.change?.({...query,sort:{column:name,type:query.sort?.type??"auto",desc:sorted?!query.sort?.desc:false}})}>
         {sorted?(query.sort?.desc?<ArrowDown/>:<ArrowUp/>):<ArrowUpDown/>}</button>
        <button title={"筛选 "+name} className={"icon"+(active?" accent":"")} onClick={()=>show({column:name})}><ListFilter/></button></>}
       </div>
       <ColumnSizer name={name} width={w}
        onPreview={v=>size(v===undefined?undefined:{...config.width,[name]:v})}
        onChange={v=>applyWidth(name,v)} onFit={()=>fitColumn(name)}/>
      </th>
     })}
     {rightGap>0&&<th aria-hidden className="rc-gap" style={{minWidth:rightGap}}/>}
     <th className="trail"><button type="button" className="rc-next" title="向右查看被遮挡的列" aria-label="向右查看被遮挡的列" onClick={()=>revealNextColumn(1)}>›</button>详情</th>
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
       {sourceCol&&<td className="origin"><SourceHint item={hit}>{hit.file} / {sheetLabel(hit)}</SourceHint></td>}
       {batch&&<td data-keywords="" title={hit.matchedKeywords.join("、")}>{hit.matchedKeywords.join("、")}</td>}
       {p.remove&&<td onClick={()=>p.detail(hit)} title="编辑备注">{hit.note||"添加备注"}</td>}
       {leftGap>0&&<td aria-hidden className="rc-gap"/>}
       {compact?<><td onClick={()=>p.detail(hit)}><SourceHint item={hit}>{hit.file}</SourceHint></td><td onClick={()=>p.detail(hit)}><SourceHint item={hit}>{sheetLabel(hit)}</SourceHint></td><td onClick={e=>{if(p.area!=="result"||!(e.target as HTMLElement).closest("[data-field]"))p.detail(hit)}} className="digest">{digest(hit)}</td></>:
       displayed.map(name=>{
        const different=compare&&hit.meta?.differentColumns?.includes(name)
        const i=cellIndex(hit,name)
        const val=hit.values[i]??"",marked=cells?.includes(name)||(drawRows.includes(hit.id)&&drawCols.includes(name))
        const hidden=hit.meta?.hiddenCols?.includes(i),inherited=hit.meta?.inherited?.includes(i),masked=p.area==="collection"&&hit.projection?.length&&!hit.projection.includes(name)
        const tag=hidden?"原表隐藏列　":inherited?"合并单元格继承值　":masked?"未收集此列　":""
        const w=cellWidth(name)
        return <td key={name} tabIndex={-1} data-field={name} className={"cell"+(different?" conflict":"")+(marked?" marked":"")+(tag?" annotated":"")+(hit.matchedColumns?.includes(name)?" matched":"")} title={(different?"主表值　"+(hit.meta.primaryValues?.[name]||"（空）")+"\n当前值　":"")+tag+val} style={{width:w,minWidth:w,maxWidth:w}}
         onMouseDown={e=>{
          if(e.button!==0)return
          e.preventDefault();(document.activeElement as HTMLElement)?.blur()
          const to={id:hit.id,column:name},from=e.shiftKey&&anchors[g]?.column?anchors[g]:to
          anchors[g]=from;drag.current={from,to,append:e.ctrlKey||e.metaKey};draw(drag.current)
         }}
         onMouseEnter={()=>{if(drag.current){single.moved.current=true;drag.current={...drag.current,to:{id:hit.id,column:name}};draw(drag.current)}}}
        ><span className="rc-value">{highlight(val)}</span></td>
       })}
       {rightGap>0&&<td aria-hidden className="rc-gap"/>}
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
  {menu.view}
  {expandedCopy&&columns===expandedCopy.columns&&items.includes(expandedCopy.hit)&&<Modal title="确认复制全部显示列" close={()=>confirmCopy(undefined)}>
   <p className="warn">将多复制 {num(expandedCopy.extra.length)} 个{p.area==="collection"?"未收集":"未固定"}字段。</p>
   <p className="path">{expandedCopy.extra.join("、")}</p>
   <div className="buttons"><button data-initial-focus onClick={()=>confirmCopy(undefined)}>取消</button>
    <button className="primary" onClick={()=>{copyRow(expandedCopy.hit,columns);confirmCopy(undefined)}}>确认复制 {num(columns.length)} 列</button>
   </div>
  </Modal>}
  {fullText&&<Modal title={fullText.name} close={()=>preview(undefined)} wide>
   <div className="rc-full" tabIndex={0}>{fullText.value}</div>
   <div className="buttons"><button onClick={()=>exec(async()=>{await copyText(fullText.value);preview(undefined);p.notify("已复制单元格")})}><Copy/>复制完整内容</button></div>
  </Modal>}
  {dialog==="columns"&&<ColumnsDialog {...{first,close,pref,patch,group}} ignoreEmpty={!!query?.linkedCell&&pref.lookupHideEmpty} onApply={toStart}/>}
  {dialog==="picker"&&<ColumnPicker columns={columns} active={query?.filters?.filter(f=>f.group===g).map(r=>r.column)??[]} open={column=>show({column})} close={close}/>}
  {typeof dialog==="object"&&query&&p.change&&<Filter query={query} page={p.page} enhancements={p.pref.enhancements} group={g} column={dialog.column} apply={p.change} close={close}/>}
 </article>
}
