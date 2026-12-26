import {useMemo, useRef, useState} from "react"
import {useVirtualizer} from "@tanstack/react-virtual"
import {ChevronDown, ChevronsDownUp, ChevronsUpDown, Database, FileSpreadsheet, Folder, PanelLeftClose, RotateCw, Search, X} from "lucide-react"
import {rereadHint,type RereadTarget} from "./rereadFile"
import {basename, isSplitSource, splitStamp, num, type Page, type Query, type SheetRef, type Source} from "./data"
import "./SheetTree.css"

type Props = {
  catalog: Source[]
  page?: Page
  query: Query
  apply: (q: Query) => void
  close: () => void
  reread?: (target:RereadTarget) => void
  readingFile?: number
  rereadDisabled?: boolean
}
type Sheet = SheetRef & {key: string; rows: number; blocks: Set<string>}
type Book = {splitSource:boolean; lastScanMs?:number; file: string; path: string; workspaceId: number; sheets: Map<string, Sheet>}
type Row =
  | {kind:"folder";path:string}
  | {kind:"book";fileId:number;book:Book}
  | {kind:"sheet";item:Sheet;book:Book}

function treeRows(folders:Map<string,Map<number,Book>>,folded:Set<number|string>,needle:string) {
  const rows:Row[] = []
  for (const [path,folder] of folders) {
    let added = false
    for (const [fileId,book] of folder) {
      const all = [...book.sheets.values()]
      const list = !needle||book.path.toLowerCase().includes(needle)?all:all.filter(s=>s.sheet.toLowerCase().includes(needle))
      if (!list.length) continue
      if (!added) {
        rows.push({kind:"folder",path})
        added=true
      }
      if (folded.has(path)) break
      rows.push({kind:"book",fileId,book})
      if (!folded.has(fileId)) for (const item of list) rows.push({kind:"sheet",item,book})
    }
  }
  return rows
}

const splitFolder = "拆分库（只读）"
const bookHint = (book:Book) => book.path+(book.splitSource?"\n只读快照 · "+splitStamp(book.lastScanMs)+" · 仅手动刷新":"")
const sheetKey = (s: SheetRef) => JSON.stringify([s.fileId, s.sheet])
const compact = new Intl.NumberFormat("zh-CN", {notation:"compact", maximumFractionDigits:1})
const countLabel = (n: number) => n < 10000 ? num(n) : compact.format(n)

// The catalog describes blocks. A sheet with multiple blocks needs a single checkbox.
function foldersOf(catalog: Source[]) {
  const folders = new Map<string, Map<number, Book>>()
  if(catalog.some(isSplitSource))folders.set(splitFolder,new Map())
  let size = 0
  for (const src of catalog) {
    const path = isSplitSource(src)?splitFolder:src.path.slice(0, Math.max(0,src.path.lastIndexOf("/"),src.path.lastIndexOf("\\")))
    const folder = folders.get(path) ?? new Map<number, Book>()
    folders.set(path,folder)
    const book = folder.get(src.fileId) ?? {splitSource:isSplitSource(src),lastScanMs:src.lastScanMs,file:src.file,path:src.path,workspaceId:src.workspaceId,sheets:new Map<string, Sheet>()}
    folder.set(src.fileId,book)
    const {fileId,sheet,block} = src
    let item = book.sheets.get(sheet)
    if (!item) {
      item = {fileId,sheet,key:sheetKey(src),rows:0,blocks:new Set()}
      book.sheets.set(sheet,item)
      size++
    }
    item.rows += src.rows ?? 0
    item.blocks.add(block)
  }
  return {folders,size}
}

export function SheetTree({catalog,page,query,apply,close,reread,readingFile,rereadDisabled}: Props) {
  const {folders,size} = useMemo(()=>foldersOf(catalog),[catalog])
  const [filter,setFilter] = useState("")
  const [folded,fold] = useState<Set<number|string>>(new Set())
  const needle = filter.trim().toLowerCase()
  const scroller = useRef<HTMLDivElement>(null)
  const rows = useMemo(()=>treeRows(folders,folded,needle),[folders,folded,needle])
  const virtual = useVirtualizer({count:rows.length, getScrollElement:()=>scroller.current, estimateSize:()=>29, overscan:10})
  const hits = useMemo(()=>new Map(page?.sheetCounts?.map(s=>[sheetKey(s),s.count])),[page?.sheetCounts])
  const scoped = !!(query.sheetScope?.length||query.workspaceId||query.fileId||query.sheet||query.block)
  const selected = useMemo(()=>{
    const ids = new Set(query.sheetScope?.map(sheetKey))
    const marked = new Map<string,SheetRef>()
    if (scoped) for (const folder of folders.values()) for (const [fileId,book] of folder) {
      if (query.workspaceId && query.workspaceId!==book.workspaceId || query.fileId && query.fileId!==fileId) continue
      for (const {key,sheet,blocks} of book.sheets.values()) {
        if (ids.size && !ids.has(key) || query.sheet && query.sheet!==sheet || query.block && !blocks.has(query.block)) continue
        marked.set(key,{fileId,sheet})
      }
    }
    return marked
  },[folders,scoped,query.sheetScope,query.workspaceId,query.fileId,query.sheet,query.block])

  function choose(sheets: SheetRef[]) {
    apply({...query,workspaceId:undefined,fileId:undefined,sheet:undefined,block:undefined,
      filters:undefined,sheetScope:sheets.length?sheets:undefined})
  }
  function toggle(sheets: Sheet[],checked: boolean) {
    const next = new Map(selected)
    for (const {fileId,sheet,key} of sheets) {
      if (checked) next.set(key,{fileId,sheet})
      else next.delete(key)
    }
    choose([...next.values()])
  }
  function flip(id: number|string) {
    const next = new Set(folded)
    if (!next.delete(id)) next.add(id)
    fold(next)
  }
  function collapseAll() {
    const keys = new Set<string|number>()
    for (const [path,folder] of folders) {
      keys.add(path)
      for (const id of folder.keys()) keys.add(id)
    }
    fold(keys)
  }
  function sheetRow(item: Sheet,book: Book) {
    const {sheet,fileId,key,rows} = item
    const active = selected.has(key)
    const outside = scoped && !active
    const count = hits.get(key)??0
    const status = outside?"范围外":!page?"等待查询":page.total===null?"统计中":"命中 "+num(count)+" 行"
    return <div className={"st-sheet line"+(active?" st-selected":"")}>
      <input type="checkbox" aria-label={"勾选工作表 "+book.file+" / "+sheet} checked={active} onChange={e=>toggle([item],e.target.checked)}/>
      <button className="bare grow" aria-pressed={active && selected.size===1}
        title={bookHint(book)+"\n"+sheet+" · "+status+" / 共 "+num(rows)+" 行\n点击只查此表，勾选可多选"}
        onClick={()=>choose([{fileId,sheet}])}>
        <span className="grow clip">{sheet}</span>
        <small><b>{outside?"—":!page||page.total===null?"…":countLabel(count)}</b> / {countLabel(rows)}</small>
      </button>
    </div>
  }

  function rowContent(row: Row) {
    if (row.kind==="sheet") return sheetRow(row.item,row.book)
    if (row.kind==="folder") {
      const {path} = row
      return <button className="st-folder bare" aria-expanded={!folded.has(path)} title={path} onClick={()=>flip(path)}>
        <ChevronDown className={folded.has(path)?"closed":""}/>{path===splitFolder?<Database className="accent"/>:<Folder/>}<span className="grow clip">{basename(path)||"本地文件"}</span>
      </button>
    }
    const {fileId,book} = row
    const all = [...book.sheets.values()]
    const n = all.filter(s=>selected.has(s.key)).length
    return <div className="st-book line">
      <input type="checkbox" title="选择文件中的全部工作表" aria-label={"勾选整个文件 "+book.file}
        checked={n===all.length} ref={el=>{if(el) el.indeterminate=n>0&&n<all.length}}
        onChange={e=>toggle(all,e.target.checked)}/>
      <button className="bare grow" aria-expanded={!folded.has(fileId)} title={book.splitSource?bookHint(book):book.path+" · "+num(all.length)+" 张工作表"} onClick={()=>flip(fileId)}>
        <ChevronDown className={folded.has(fileId)?"closed":""}/>{book.splitSource?<Database className="accent"/>:<FileSpreadsheet className="accent"/>}<span className="grow clip">{book.file}</span>
      </button>
      {reread&&!book.splitSource&&<button className="icon st-reread" disabled={rereadDisabled||readingFile!==undefined}
        title={book.path+"\n"+rereadHint} aria-label={"重新读取 "+book.path} aria-busy={readingFile===fileId}
        onClick={()=>reread({id:fileId,file:book.file,splitSource:book.splitSource})}>
        <RotateCw className={readingFile===fileId?"spin":""}/>
      </button>}
    </div>
  }
  function search(value:string) {
    virtual.scrollToOffset(0)
    setFilter(value)
    if (value) fold(new Set())
  }
  return <nav className="sheet-tree" aria-label="工作表导航">
    <div className="line st-heading">
      <strong className="grow">工作表</strong>
      <button className="icon" title="展开全部文件" aria-label="展开全部文件" onClick={()=>fold(new Set())}><ChevronsUpDown/></button>
      <button className="icon" title="折叠全部文件" aria-label="折叠全部文件" onClick={collapseAll}><ChevronsDownUp/></button>
      <button className="icon" title="收起工作表导航" aria-label="收起工作表导航" onClick={close}><PanelLeftClose/></button>
    </div>
    <div className="line st-input">
      <Search/>
      <input className="grow" aria-label="筛选文件或工作表" placeholder="查找文件或工作表" value={filter} onChange={e=>search(e.target.value)}/>
      {filter&&<button className="icon" title="清空查找" aria-label="清空查找" onClick={()=>search("")}><X/></button>}
    </div>
    <div className="line st-scope">
      {scoped?<button className="bare accent" title="清除工作表范围，恢复全部来源" onClick={()=>choose([])}>已选 {num(selected.size)} 张<X/></button>
        :<small>全部 {num(size)} 张</small>}
      <small title="当前查询命中行数与该工作表的收录行数">命中 / 总行</small>
    </div>
    <div ref={scroller} className="st-list">
      {rows.length?<ul style={{height:virtual.getTotalSize()}}>
        {virtual.getVirtualItems().map(({index,start})=>{
          const row = rows[index]
          const id = row.kind==="folder"?row.path:row.kind==="book"?row.fileId:row.item.key
          return <li key={row.kind+id} style={{top:start}} aria-posinset={index+1} aria-setsize={rows.length}>
            {rowContent(row)}
          </li>
        })}
      </ul>:<p>{size?"没有符合条件的工作表":page?"暂无已收录的工作表":"正在读取工作表…"}</p>}
    </div>
  </nav>
}
