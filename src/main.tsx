import { useEffect, useRef, useState } from "react"
import { createRoot } from "react-dom/client"
import { listen } from "@tauri-apps/api/event"
import {
  AlertTriangle, ArrowLeftRight, CheckCircle2, ChevronDown, ChevronLeft, ChevronRight,
  CircleHelp, Copy, Database, Download, ExternalLink, Folder, FolderPlus, LoaderCircle,
  Pin, RefreshCw, Search, SearchX, Trash2, X
} from "lucide-react"
import { address, api, basename, limit, project, schema, visible,
  type Columns, type Format, type Hit, type Mode, type Page, type Progress, type Root, type Stats } from "./data"
import { Brand, Modal, SyntaxHelp, Welcome } from "./Chrome"
import { emptySelection, Results } from "./Results"
import "./style.css"

type Popup = {kind:"help"|"library"|"issues"|"save"} | {kind:"remove";root:Root} |
  {kind:"detail";hit:Hit;pins:boolean} | {kind:"columns";hit:Hit}
const initial:Page={items:[],hasMore:false}
const number=(n:number)=>n.toLocaleString("zh-CN")
function App() {
  const [library,setLibrary]=useState<string|null>()
  const [error,setError]=useState("")
  const [busy,setBusy]=useState("")
  const [note,notify]=useState("")
  const [popup,show]=useState<Popup>()
  const [stats,setStats]=useState<Stats>()
  const [progress,setProgress]=useState<Progress>()
  const [pins,setPins]=useState<Hit[]>([])
  const [expanded,expand]=useState(true)
  const [page,setPage]=useState<Page>(initial)
  const [offset,move]=useState(0)
  const [input,type]=useState("")
  const [composing,compose]=useState(false)
  const [query,submit]=useState("")
  const [revision,refresh]=useState(0)
  const [loading,setLoading]=useState(false)
  const [searchError,fail]=useState("")
  const [chosen,select]=useState(emptySelection)
  const [columns,configure]=useState<Columns>({})
  const [mode,setMode]=useState<Mode>("excel")
  const [header,include]=useState(true)
  const fixedHeader=mode==="markdown"||mode==="card"
  const [source,attach]=useState(false)
  const [elapsed,time]=useState(0)
  const field=useRef<HTMLInputElement>(null)
  const scroller=useRef<HTMLDivElement>(null)
  const bump=()=>refresh(v=>v+1)
  const close=()=>show(undefined)
  const selected=Array.from(chosen.rows.values())
  const count=selected.length

  async function run(label:string,action:()=>Promise<void>) {
    if (busy) return
    setBusy(label); setError(""); notify("")
    try { await action() }
    catch (e) { setError(String(e)) }
    finally { setBusy("");setProgress(undefined) }
  }
  useEffect(()=>{
    let active=true
    api.boot().then(p=>{if(active)setLibrary(p)}).catch(e=>{setError(String(e));setLibrary(null)})
    const stop=listen<Progress>("scan-progress",e=>{if(active)setProgress(e.payload)})
    return ()=>{active=false;void stop.then(f=>f()).catch(()=>{})}
  },[])
  useEffect(()=>{
    if(!note)return
    const id=setTimeout(()=>notify(""),4500)
    return ()=>clearTimeout(id)
  },[note])
  useEffect(()=>{
    if(!library)return
    let active=true
    Promise.all([api.stats(),api.pins()]).then(([info,list])=>{
      if(active) {setStats(info);setPins(list)}
    }).catch(e=>{if(active)setError(String(e))})
    return ()=>{active=false}
  },[library,revision])
  useEffect(()=>{
    if(!library)return
    let active=true
    const start=performance.now()
    setLoading(true);fail("");setPage(initial)
    api.search(query,offset).then(result=>{
      if(!active)return
      setPage(result);time(Math.round(performance.now()-start));scroller.current?.scrollTo(0,0)
    }).catch(e=>{if(active)fail(String(e))}).finally(()=>{if(active)setLoading(false)})
    return ()=>{active=false}
  },[library,query,offset,revision])
  function search(value:string) {
    move(0);submit(value)
    select(prev=>prev.pins?prev:emptySelection())
  }
  useEffect(()=>{
    if(composing || input===query)return
    const timer=setTimeout(()=>search(input),150)
    return ()=>clearTimeout(timer)
  },[input,composing,query])
  useEffect(()=>{
    function key(e:KeyboardEvent) {
      if(popup||!library||!e.ctrlKey)return
      const k=e.key.toLowerCase()
      if(k==="k"||k==="f") {e.preventDefault();field.current?.focus();field.current?.select()}
      if(k==="c"&&count&&!window.getSelection()?.toString()&&!(e.target instanceof HTMLElement&&e.target.matches('input:not([type="checkbox"]),textarea,[contenteditable="true"]'))){
        e.preventDefault();copy()
      }
    }
    window.addEventListener("keydown",key)
    return ()=>window.removeEventListener("keydown",key)
  })
  function choose(existing:boolean) {
    void run("选择索引库",async()=>{
      const path=await api.choose(existing)
      if(!path)return
      close();setStats(undefined);setPins([]);setPage(initial);select(emptySelection())
      type("");submit("");move(0);configure({});expand(true);setLibrary(path);bump()
    })
  }
  function folders(add:boolean,remove?:Root) {
    close()
    void run(remove?"移除文件夹":add?"添加文件夹":"同步索引",async()=>{
      const info=remove ? await api.remove(remove.id) : await api.scan(add)
      if(!info)return
      setStats(info);move(0);select(emptySelection());bump()
      notify(remove?"已移除索引，原文件和图钉保留":`更新 ${info.updated} 个文件，跳过 ${info.skipped} 个未变文件`)
    })
  }
  function pinRows(rows:Hit[]) {
    close();expand(true)
    const ids=rows.filter(item=>!item.pinned).map(item=>item.id)
    if(!ids.length) {notify("已在图钉对照区");return}
    void run("固定记录",async()=>{
      await api.pin(ids);select(emptySelection());bump();notify("已固定到图钉对照区")
    })
  }
  function toggle(hit:Hit,isPin:boolean) {
    if(!isPin){pinRows([hit]);return}
    close()
    void run("取消固定",async()=>{await api.unpin(hit.id);select(emptySelection());bump();notify("已取消固定")})
  }
  function openRow(hit:Hit,isPin:boolean) {
    close()
    void run("打开来源",async()=>{
      await api.open(hit.id,isPin)
      notify(`已请求打开文件，请定位至 ${hit.sheet} · ${address(hit)}`)
    })
  }
  function copy(){
    void run("复制",async()=>{
      await api.copy(project(selected,columns,source),mode,fixedHeader||header)
      notify(`已复制 ${count} 行`)
    })
  }
  function save(format:Format){
    close()
    void run("保存新表",async()=>{
      const path=await api.save(project(selected,columns,source),format)
      if(path)notify(`已保存 ${count} 行到 ${path}`)
    })
  }
  const props={
    columns,chosen,onChange:select,onPin:toggle,onOpen:openRow,busy:!!busy,
    onDetail:(hit:Hit,pins:boolean)=>show({kind:"detail",hit,pins}),
    onColumns:(hit:Hit)=>show({kind:"columns",hit})
  }

  if(library===undefined)return <div className="center"><LoaderCircle className="spin"/>正在打开资料库…</div>
  if(!library)return <Welcome busy={busy} error={error} choose={choose}/>
  const problem=!!stats?.issues.length
  const adding=!stats?.roots.length
  const pinMode=chosen.pins&&count>0
  const pathLabel=basename(library)
  return <div className="app">
    <aside>
      <Brand/>
      <button className="db" title={library} disabled={!!busy} onClick={()=>show({kind:"library"})}>
        <Database/><div className="grow"><small>本机资料库</small><strong className="clip">{pathLabel}</strong></div><ArrowLeftRight/>
      </button>
      <div className="totals">
        <div><strong>{stats?number(stats.files):"–"}</strong><small>文件</small></div>
        <div><strong>{stats?number(stats.rows):"–"}</strong><small>数据行</small></div>
      </div>
      <div className="folders">
        <h3>来源文件夹</h3>
        {stats?.roots.map(root=><div className="line source" key={root.id}>
          <Folder/><span title={root.path} className="clip grow">{basename(root.path)}</span>
          <button className="icon" title="移除文件夹" onClick={()=>show({kind:"remove",root})} disabled={!!busy}><Trash2/></button>
        </div>)}
        <button disabled={!!busy} className="add" onClick={()=>folders(true)}><FolderPlus/>添加文件夹</button>
      </div>
      <div className="local"><small>Windows 预览版</small><small>手动同步 · 索引未加密</small></div>
    </aside>
    <main className="workspace">
      <header className="search line">
        <div className="input grow line">
          <Search/>
          <input ref={field} autoFocus value={input} aria-label="搜索表格" placeholder="搜索客户、合同、订单、项目或负责人"
            onChange={e=>type(e.target.value)} onCompositionStart={()=>compose(true)}
            onCompositionEnd={e=>{compose(false);type(e.currentTarget.value)}}
            onKeyDown={e=>{
              if(e.nativeEvent.isComposing)return
              if(e.key==="Enter"){search(input);if(input===query)bump()}
              if(e.key==="Escape")type("")
            }}/>
          {input?<button className="icon" aria-label="清空搜索" onClick={()=>{type("");search("");field.current?.focus()}}><X/></button>:<kbd>Ctrl K</kbd>}
        </div>
        <button className="bare" onClick={()=>show({kind:"help"})}><CircleHelp/>搜索语法</button>
        <button onClick={()=>folders(false)} disabled={!!busy||adding}><RefreshCw className={busy==="同步索引"?"spin":""}/>增量同步</button>
      </header>
      {problem&&<button className="notice" onClick={()=>show({kind:"issues"})}>
        <AlertTriangle/>{stats.issues.length} 项待处理，仅在已读取范围内查询 · 查看详情<ChevronRight/>
      </button>}
      {pins.length>0&&<section className="dock">
        <button className="bare" onClick={()=>expand(!expanded)}><Pin/>图钉对照 · {pins.length} 条快照<ChevronDown className={expanded?"":"closed"}/></button>
        {expanded&&<div className="pinbody"><Results {...props} pins query="" items={pins}/></div>}
      </section>}
      <div className="tools line">
        <strong>{count?(pinMode?"图钉":"已选")+" "+count+" 行":query?"搜索结果":"全部记录"}</strong>
        {count>0&&<button className="icon" title="清空选择" onClick={()=>select(emptySelection())}><X/></button>}
        {count>0&&!pinMode&&<button className="bare" disabled={!!busy} onClick={()=>pinRows(selected)}><Pin/>固定</button>}
        <div className="grow"/>
        <select aria-label="复制模式" value={mode} onChange={e=>setMode(e.target.value as Mode)}>
          <option value="excel">Excel / WPS</option><option value="card">聊天卡片</option>
          <option value="markdown">Markdown</option><option value="plain">纯文本</option>
        </select>
        <label><input type="checkbox" checked={fixedHeader||header} disabled={fixedHeader} onChange={e=>include(e.target.checked)}/>含表头</label>
        <label><input type="checkbox" checked={source} onChange={e=>attach(e.target.checked)}/>附来源</label>
        <button disabled={!count||!!busy} onClick={copy} title="复制选中行 Ctrl+C"><Copy/>复制</button>
        <button disabled={!count||!!busy} className="primary" onClick={()=>show({kind:"save"})}><Download/>下载新表</button>
      </div>
      <div className="results" ref={scroller}>
        {searchError?<div className="center error">{searchError}<button onClick={bump}>重试</button></div>:
          loading||!stats?<div className="center"><LoaderCircle className="spin"/>正在查询…</div>:
          !page.items.length?<div className="center">
            {adding?<FolderPlus/>:<SearchX/>}
            <h2>{adding?"添加第一个表格文件夹":query?"未找到匹配的记录":"暂无可检索的数据"}</h2>
            <p>{adding?"自动读取子目录中的 Excel 和 CSV 文件，保留源表原貌。":query?"尝试缩短关键词，或移除部分限定条件。":"请核对文件夹内容和同步状态。"}</p>
            {adding?<button className="primary" disabled={!!busy} onClick={()=>folders(true)}><FolderPlus/>添加文件夹</button>:
              query&&<button onClick={()=>{type("");search("")}}>查看全部记录</button>}
          </div>:<Results {...props} pins={false} items={page.items} query={query}/>}
      </div>
      <footer className="line">
        <div className="line grow clip">
          {busy?<><LoaderCircle className="spin"/><span className="clip">{busy} {progress&&`${progress.done}/${progress.total} · ${progress.file}`}</span></>:
           <><span className="clip" title={library}>{library}</span><small>· {elapsed} ms</small></>}
        </div>
        <span>{page.items.length?`${number(offset+1)} – ${number(offset+page.items.length)} 行`:"0 行"}</span>
        <button className="icon" title="上一页" disabled={!offset||loading||!!busy} onClick={()=>move(offset-limit)}><ChevronLeft/></button>
        <span>第 {offset/limit+1} 页</span>
        <button className="icon" title="下一页" disabled={!page.hasMore||loading||!!busy} onClick={()=>move(offset+limit)}><ChevronRight/></button>
      </footer>
    </main>
    {popup?.kind==="library"&&<Modal title="切换本机资料库" close={close}>
      <small>当前索引库</small><p className="path">{library}</p>
      <p>切换资料库将清空当前勾选。图钉与索引保留在原库中。预览版使用未加密的本机索引，需要手动同步。</p>
      <div className="buttons">
        <button onClick={()=>{close();choose(true)}}>打开已有库</button>
        <button className="primary" onClick={()=>{close();choose(false)}}>新建索引库</button>
      </div>
    </Modal>}
    {popup?.kind==="issues"&&<Modal title="同步详情" close={close}>
      {stats?.issues.map((issue,i)=><p key={i} className="path">{issue}</p>)}
    </Modal>}
    {popup?.kind==="help"&&<Modal title="搜索语法" close={close}><SyntaxHelp/></Modal>}
    {popup?.kind==="remove"&&<Modal title="移除来源文件夹？" close={close}>
      <p className="path">{popup.root.path}</p>
      <p>将从当前资料库清除此文件夹的索引。原文件和已固定的快照会保留。</p>
      <div className="buttons"><button onClick={close}>取消</button>
        <button className="danger" onClick={()=>folders(false,popup.root)}>移除索引</button>
      </div>
    </Modal>}
    {popup?.kind==="save"&&<Modal title="下载为新表格" close={close}>
      <p>将{pinMode?"图钉区":"结果区"}已选的 {count} 行另存为新表。按当前显示列的顺序保留表头，不同表格按列名合并对齐。</p>
      <p>建议使用 XLSX 保留长编号和前导零。CSV 中的编号可能被办公软件自动转换。</p>
      <label><input type="checkbox" checked={source} onChange={e=>attach(e.target.checked)}/>附带来源文件名、工作表、表块和行号</label>
      <div className="buttons">
        <button onClick={()=>save("csv")}>保存 CSV</button>
        <button className="primary" onClick={()=>save("xlsx")}><Download/>保存 XLSX</button>
      </div>
    </Modal>}
    {popup?.kind==="columns"&&<Modal title="显示列" close={close}>
      <p>同步应用到列头相同的分组。勾选顺序决定复制和导出的列序。</p>
      {popup.hit.headers.map((name,i)=>{
        const checked=visible(popup.hit,columns)
        return <label key={i} className="field">
          <input type="checkbox" checked={checked.includes(i)} disabled={checked.length===1&&checked[0]===i}
            onChange={e=>configure({...columns,[schema(popup.hit)]:e.target.checked?[...checked,i]:checked.filter(v=>v!==i)})}/>
          <span className="grow">{name}</span><small>{checked.includes(i)?"第 "+(checked.indexOf(i)+1)+" 列":"隐藏"}</small>
        </label>
      })}
      <div className="buttons">
        <button onClick={()=>configure({...columns,[schema(popup.hit)]:popup.hit.headers.map((_,i)=>i)})}>恢复原列顺序</button>
        <button className="primary" onClick={close}>完成</button>
      </div>
    </Modal>}
    {popup?.kind==="detail"&&<Modal title={popup.pins?"图钉快照":"记录详情"} close={close} drawer>
      <strong>{popup.hit.file}</strong>
      <p className="path">{popup.hit.path}</p>
      <p>{popup.hit.sheet} · {popup.hit.block} · {address(popup.hit)} · 第 {popup.hit.row} 行</p>
      {popup.hit.stale&&<p className="warn">显示的是上次同步的记录，请核对原表。</p>}
      <div className="buttons">
        <button onClick={()=>openRow(popup.hit,popup.pins)} disabled={!!busy}><ExternalLink/>打开原文件</button>
        <button onClick={()=>toggle(popup.hit,popup.pins)} disabled={!!busy}><Pin/>{popup.pins?"取消固定":popup.hit.pinned?"查看图钉":"固定此行"}</button>
      </div>
      <dl className="details">{popup.hit.headers.map((key,i)=><div key={i} className="line">
        <div className="grow"><dt>{key}</dt><dd>{popup.hit.values[i]||"—"}</dd></div>
        <button className="icon" title={"复制 "+key} disabled={!popup.hit.values[i]||!!busy} onClick={()=>{
          const value=popup.hit.values[i]
          close()
          void run("复制字段",async()=>{await api.copy({headers:[key],rows:[[value]]},"plain",false);notify("已复制 "+key)})
        }}><Copy/></button>
      </div>)}</dl>
    </Modal>}
    {(note||error)&&<div className={"toast line"+(error?" failure":"")} role={error?"alert":"status"}>
      {error?<AlertTriangle/>:<CheckCircle2/>}<span>{error||note}</span>
      <button className="icon" aria-label="关闭提示" onClick={()=>{notify("");setError("")}}><X/></button>
    </div>}
  </div>
}
createRoot(document.getElementById("root")!).render(<App/>)
