import {useState,useMemo,useRef} from "react"
import {parseBatch,encodeBatch,inspectBatchColumns,foldBatch} from "./batchInput"
import {Copy, Trash2, X, SquarePen, Save, Check, ListFilter, Search, ChevronDown} from "lucide-react"
import {Modal} from "./Chrome"
import {isSplitSource,words,distinct,engine,copyText,copyTable,getValue,type Source,type Hit,type Scope,type Patch,type UI,type Batch,type Page,type Saved,type View,type Stats,type TableData,type CopySpec,type Alias} from "./data"

export function Text({value,onChange,placeholder="",title=""}:{value:string;onChange:(s:string)=>void;placeholder?:string;title?:string}){
 return <input className="txt grow" value={value} title={title} placeholder={placeholder} onChange={e=>onChange(e.target.value)}/>
}
export function Tick({v,change,label}:{v?:boolean;change:(n:boolean)=>void;label:string}){
 return <label><input type="checkbox" checked={!!v} onChange={e=>change(e.target.checked)}/>{label}</label>
}
export function Pick({label,values,value,set}:{label:string;values:string[];value?:string;set:(value:string)=>void}){
 return <select title={label} aria-label={label} value={value??""} onChange={e=>set(e.target.value)}>
  <option value="">{label}</option>{values.map(x=><option key={x}>{x}</option>)}
 </select>
}
type PrefProps={pref:UI;patch:Patch;close:()=>void}
type Catalog={catalog:Source[];stats:Stats}
export function ScopeInput({catalog,stats,scope,apply}:Catalog&{scope:Scope;apply:(s:Scope)=>void}){
 const files=catalog.filter(c=>!scope.workspaceId||c.workspaceId===scope.workspaceId)
 const sources=files.filter(c=>c.fileId===scope.fileId)
 return <div className="stack">
  <select aria-label="工作区" value={scope.workspaceId||""} onChange={e=>apply({workspaceId:+e.target.value||undefined})}>
   <option value="">全部工作区</option>{stats.roots.map(r=><option key={r.id} value={r.id} disabled={r.enabled===false}>{isSplitSource(r)&&"拆分库（只读） · "}{r.path}</option>)}
  </select>
  <select aria-label="来源文件" value={scope.fileId||""} onChange={e=>apply({...scope,fileId:+e.target.value||undefined,sheet:undefined,block:undefined,sheetScope:undefined})}>
   <option value="">全部文件</option>{[...new Map(files.map(x=>[x.fileId,x.path]))].map(([id,path])=><option value={id} key={id}>{path}</option>)}
  </select>
  <Pick label="全部工作表" values={distinct(sources.map(s=>s.sheet))} value={scope.sheet} set={s=>apply({...scope,sheet:s||undefined,block:undefined})}/>
  {!sources.some(isSplitSource)&&<Pick label="全部表块" values={distinct(sources.filter(s=>scope.sheet===s.sheet).map(c=>c.block))} value={scope.block} set={b=>apply({...scope,block:b||undefined})}/>}
 </div>
}
export const scopes=(q:Scope)=>({workspaceId:q.workspaceId,fileId:q.fileId,sheet:q.sheet,block:q.block})
export const suggestions:Alias[]=[{name:"客户",columns:["客户名称","客户全称","公司名称"]},{name:"合同号",columns:["合同编号","合同号"]},{name:"订单号",columns:["订单编号","订单号"]},{name:"项目",columns:["项目名称","项目"]},{name:"负责人",columns:["负责人","销售负责人"]}]
const extLabels=[["subsequence","不连续匹配"],["pinyin","全拼"],["initials","首字母"],["abbr","企业简称"],["typo","名称容错"]]
export function SearchOptions({catalog,stats,pref,patch,close,scope,apply}:Catalog&PrefProps&{scope:Scope;apply:(s:Scope)=>void}){
 const [source,set]=useState(scope), [ext,change]=useState(pref.enhancements)
 return <Modal title="搜索范围与匹配方式" close={close}>
  {!!source.sheetScope?.length&&<p>当前只搜 {source.sheetScope.map(s=>(catalog.find(c=>c.fileId===s.fileId)?.file??"未知来源")+" / "+s.sheet).join("、")}。以下选项可替换此范围。<button className="bare" onClick={()=>set({...source,sheetScope:undefined})}>清除多选</button></p>}
  <ScopeInput {...{catalog,stats,scope:source,apply:set}}/>
  <div className="wrap pad">
   {([["onlineOnly","仅在线数据"],["history","包含历史数据"],["visibleOnly","仅原表可见区域"],["searchFormulas","检索公式文字"]] as const).map(([key,label])=>
    <Tick key={key} v={source[key]} change={v=>set({...source,[key]:v})} label={label}/>)}
  </div>
  <h3>扩展匹配 · 本库单搜</h3>
  <div className="wrap pad">{extLabels.map(([key,label])=><Tick key={key} label={label} v={ext.includes(key)} change={v=>change(v?[...ext,key]:ext.filter(k=>k!==key))}/>)}</div>
  <p>扩展结果单独列出，确认身份后可逐条加入收集。整格对账不启用扩展匹配。</p>
  <div className="buttons"><button onClick={()=>{set({});change([])}}>重置</button><button className="primary" onClick={()=>{patch({enhancements:ext});apply(source);close()}}>应用范围</button></div>
 </Modal>
}
export function AliasDialog({catalog,stats,pref,patch,close}:Catalog&PrefProps){
 const [scope,setScope]=useState<Scope>({})
 const [aliases,set]=useState(pref.aliases)
 const [pinyin,spell]=useState(Object.entries(pref.pinyin).map(x=>x.join("=")).join("\n"))
 const [abbr,abbreviate]=useState(Object.entries(pref.abbr).map(([k,v])=>k+"="+v.join("，")).join("\n"))
 const [name,type]=useState(""),[cols,list]=useState("")
 const add=(a:Alias)=>{
  const others=aliases.filter(item=>item.name!==a.name||JSON.stringify(scopes(item))!==JSON.stringify(scopes(scope)))
  set([...others,{...a,...scopes(scope)}]);type("");list("")
 }
 const entries=(s:string)=>s.split("\n").map(l=>l.split("=").map(v=>v.trim())).filter(([a,b])=>a&&b)
 const [err,fail]=useState("")
 function save(){
  for(const s of [abbr,pinyin])if(s.split("\n").some(line=>line.trim()&&!/^[^=]+=[^=]+$/.test(line)))return fail("词典请按每行「原词=拼音或全称」填写。")
  patch({aliases,pinyin:Object.fromEntries(entries(pinyin)),abbr:Object.fromEntries(entries(abbr).map(([k,v])=>[k,words(v)]))});close()
 }
 return <Modal title="字段管理与词典" close={close}>
  <p>将同义列映射到一个检索字段。局部规则优先，不改写原列名。</p>
  {aliases.map((a,i)=><div key={i} className="prefrow line"><div className="grow">
   <strong>{a.name}</strong>　{a.columns.join("、")}<p>{[stats.roots.find(x=>x.id===a.workspaceId)?.path,catalog.find(s=>s.fileId===a.fileId)?.file,a.sheet,a.block].filter(Boolean).join(" / ")||"整个资料库"}</p>
  </div><button title="编辑规则" className="icon" onClick={()=>{type(a.name);list(a.columns.join("，"));setScope(scopes(a))}}><SquarePen/></button><button title="删除规则" className="icon" onClick={()=>set(aliases.filter(x=>x!==a))}><Trash2/></button></div>)}
  <details><summary>限制新规则范围</summary><ScopeInput {...{catalog,stats,scope,apply:setScope}}/></details>
  <div className="wrap pad">{suggestions.map(a=><button key={a.name} onClick={()=>add(a)} title={a.columns.join("、")}>+ {a.name}</button>)}</div>
  <div className="stack"><Text value={name} onChange={type} placeholder="检索字段，如客户"/><Text value={cols} onChange={list} placeholder="对应原表列名，用逗号分隔"/><button disabled={!name.trim()||!words(cols).length} onClick={()=>add({name:name.trim(),columns:words(cols)})}>添加或更新本范围规则</button>
  <details><summary>本地拼音和简称词典</summary><p>每行一个等式。同一简称对应多个全称时用逗号分隔。</p>
   <textarea value={pinyin} onChange={e=>spell(e.target.value)} placeholder="重庆=chongqing"/>
   <textarea value={abbr} onChange={e=>abbreviate(e.target.value)} placeholder="云岚=云岚科技有限公司"/>
  </details></div>
  {err&&<p className="error">{err}</p>}
  <div className="buttons"><button onClick={close}>取消</button><button className="primary" onClick={save}>保存并重新查询</button></div>
 </Modal>
}
export function KeyDialog({hit,close,done}:{hit:Hit;close:()=>void;done:()=>void}){
 const [cols,pick]=useState<string[]>(hit.keyColumns??[]),[error,fail]=useState("")
 const [review,show]=useState<{rows:number;incomplete:number;duplicates:number}>()
 const [waiting,wait]=useState(false)
 async function run(preview:boolean){
  try{
   wait(true);fail("")
   const {fileId,sheet,block}=hit
   const r=await engine<NonNullable<typeof review>>("keys",{fileId,sheet,block,keyColumns:cols,preview})
   if(preview)show(r);else{done();close()}
  }catch(e){fail(String(e))}finally{wait(false)}
 }
 return <Modal title="设置识别字段" close={close}>
  <strong>{hit.file} · {hit.sheet} · {hit.block}</strong><p>选唯一业务编号，或按顺序勾选组合字段。留空可清除规则。</p>
  <fieldset disabled={waiting}>{hit.headers.map(h=><Tick key={h} label={h} v={cols.includes(h)} change={v=>{show(undefined);pick(v?[...cols,h]:cols.filter(k=>k!==h))}}/>)}</fieldset>
  {review&&<p className={review.duplicates||review.incomplete?"warn":"accent"}>共 {review.rows} 条，空值 {review.incomplete} 条，重复 {review.duplicates} 条</p>}
  {error&&<p className="error">{error}</p>}
  <div className="buttons"><button disabled={waiting} onClick={()=>run(true)}>检查完整性</button><button className="primary" disabled={waiting||!review} onClick={()=>run(false)}>保存规则</button></div>
 </Modal>
}
export function History({pref,patch,close,replay,current}:PrefProps&{replay:(q:View)=>void;current?:View}){
 const [name,set]=useState(current?.title??""),[category,tag]=useState("")
 const [edit,rename]=useState<Saved>()
 function save(){
  const target=edit??current
  if(!target||!name.trim())return
  patch({favorites:[{...target,title:name.trim(),category},...pref.favorites.filter(f=>f!==edit)]})
  rename(undefined);set("");tag("")
 }
 const row=(v:Saved,i:number,fav:boolean)=><div key={i} className="prefrow line">
  <button className="grow bare left" title={v.query.query} onClick={()=>{replay(v);close()}}><span className="clip">{fav?(v.category?v.category+" / ":"")+v.title:v.query.query}</span></button>
  {fav&&<button className="icon" title="编辑收藏" onClick={()=>{rename(v);set(v.title);tag(v.category??"")}}><SquarePen/></button>}
  <button className="icon" title="删除" onClick={()=>patch(fav?{favorites:pref.favorites.filter(x=>x!==v)}:{recent:pref.recent.filter(x=>x!==v)})}><X/></button>
 </div>
 return <Modal title="历史与收藏" close={close}>
  {(current||edit)&&<div className="line pad"><Text value={name} onChange={set} placeholder="收藏名称"/><Text value={category} onChange={tag} placeholder="分组"/><button onClick={save} disabled={!name.trim()}>{edit?"保存修改":"收藏当前"}</button></div>}
  <h3>我的收藏</h3>{pref.favorites.length?[...pref.favorites].sort((a,b)=>(a.category??"").localeCompare(b.category??"")).map((v,i)=>row(v,i,true)):<p>还没有收藏。</p>}
  <div className="line pad"><Tick v={!pref.noHistory} label="保留最近 50 条单搜" change={v=>patch({noHistory:!v})}/><div className="grow"/><button className="bare" onClick={()=>patch({recent:[]})}>清空历史</button></div>
  {pref.recent.map((v,i)=>row(v,i,false))}
 </Modal>
}
export function BatchPanel({pref,patch,close,run,initial,catalog}:PrefProps&{run:(b:Batch)=>void;initial?:Partial<Batch>;catalog:Source[]}){
 const [raw,type]=useState(()=>encodeBatch(initial?.entries??[]))
 const [mode,chooseMode]=useState(initial?.mode??pref.mode), fill=mode==="reconcile"
 const [exact,match]=useState(initial?.matchMode?initial.matchMode==="exact":fill)
 const [strict,strictly]=useState(initial?.columnExact??fill)
 const [tabs,tab]=useState(false),[commas,comma]=useState(false),[semi,semicolon]=useState(false)
 const [field,setField]=useState(initial?.columnFilter??""),[returns,setReturns]=useState(initial?.returnColumns?.join("，")??"")
 const [col,select]=useState(""),[name,setName]=useState("")
 const input=useRef<HTMLTextAreaElement>(null),picker=useRef<HTMLSelectElement>(null)
 const fieldBox=useRef<HTMLInputElement>(null),returnBox=useRef<HTMLInputElement>(null)
 const {entries,width,error,pick}=useMemo(()=>parseBatch(raw,{fill,column:col,tabs,commas,semi}),[raw,fill,col,tabs,commas,semi])
 const useful=entries.map(s=>foldBatch(s.trim())).filter(Boolean)
 const labels=useMemo(()=>fill?words(returns):[],[fill,returns])
 const {matched,fieldError,returnError}=useMemo(()=>inspectBatchColumns(catalog,pref.aliases,field,strict,labels),[catalog,pref.aliases,field,strict,labels])
 const equal=foldBatch(field.trim()).startsWith("=")
 const missingField=fill&&!field.trim()?"请填写匹配列":fieldError
 const missingReturn=fill&&!labels.length?"请填写回填列":returnError
 const inputError=error||(!useful.length?"请粘贴关键词":useful.length>2000?"超过 2,000 项，请拆批":"")
 const invalid=inputError||missingField||missingReturn
 const tip=invalid||(field.trim()?"匹配字段　"+matched.join("、"):"仅手动保存批量原文")
 function go(){
  if(invalid){
   const target=inputError?error&&pick?picker:input:missingField?fieldBox:returnBox
   target.current?.focus()
   return
  }
  run({mode,entries,matchMode:exact?"exact":"contains",columnFilter:field.trim(),columnExact:strict||equal,returnColumns:labels})
 }
 return <div className="batch" onKeyDown={e=>{if(e.ctrlKey&&e.key==="Enter"&&!e.nativeEvent.isComposing){e.preventDefault();e.stopPropagation();go()}}}>
  <div className="stack grow">
   <div className="line">
    <select aria-label="批量模式" value={mode} onChange={e=>{
     const next=e.target.value as Batch["mode"]
     chooseMode(next);patch({mode:next});match(next==="reconcile");strictly(next==="reconcile")
    }}>
     <option value="lookup">查所有相关行</option><option value="reconcile">按原序回填</option>
    </select>
    <small>{entries.length} 行 · 有效 {useful.length} · 去重 {distinct(useful).length}</small>
    <div className="grow"/><button className="icon" title="收起批量栏" onClick={close}><ChevronDown/></button>
   </div>
   <textarea ref={input} autoFocus placeholder="粘贴关键词或 Excel 多列数据。Ctrl + Enter 执行。" value={raw} onChange={e=>type(e.target.value)}/>
   <div className="line">
    {pick?<select ref={picker} title="请选择关键词列" aria-label="请选择关键词列" value={+col<=width?col:""} onChange={e=>select(e.target.value)}>
     <option value="">请选择关键词列</option>{Array.from({length:width},(_,i)=><option key={i} value={i+1}>第 {i+1} 列</option>)}
    </select>:!fill&&<Tick label="制表符" v={tabs} change={tab}/>}
    {!pick&&<><Tick label="逗号" v={commas} change={comma}/><Tick label="分号" v={semi} change={semicolon}/></>}
    <small className="clip" title={entries.slice(0,8).join(" / ")}>预览　{entries.slice(0,4).join(" / ")}</small>
   </div>
  </div>
  <div className="stack grow">
   <div className="line">
    <input ref={fieldBox} className="txt grow" value={field} onChange={e=>setField(e.target.value)} placeholder={fill?"匹配列（必填）":"限定匹配列（选填）"}/>
    <label title={equal?"去掉开头的 = 可切换列名匹配方式":"不勾选时，列名按包含或别名匹配"}><input type="checkbox" checked={strict||equal} disabled={equal} onChange={e=>strictly(e.target.checked)}/>精确列名</label>
    <Tick label="整格匹配" v={exact} change={match}/>
   </div>
   {fill&&<input ref={returnBox} className="txt" value={returns} onChange={e=>setReturns(e.target.value)} placeholder="回填列（必填，多列用逗号分隔）" title="按完整列名回填，缺列和空值分别标注"/>}
   <div className="line"><Pick label="读取清单" values={pref.batches.map(b=>b.name)} set={s=>{if(s){setName(s);type(encodeBatch(pref.batches.find(b=>b.name===s)!.entries));select("")}}}/><Text value={name} onChange={setName} placeholder="本库清单名"/>
    <button title="保存输入清单" className="icon" disabled={!name.trim()||!!inputError} onClick={()=>patch({batches:[{name,entries},...pref.batches.filter(b=>b.name!==name)]})}><Save/></button>
    <button title="删除同名清单" className="icon" disabled={!pref.batches.some(b=>b.name===name)} onClick={()=>patch({batches:pref.batches.filter(b=>b.name!==name)})}><Trash2/></button>
   </div>
   <div className="line"><small role="status" title={tip} className={"grow clip"+(invalid?" warn":"")}>{tip}</small><button className="primary" disabled={!!invalid} onClick={go}><Search/>执行查询</button></div>
  </div>
 </div>
}
export function BatchResults({page,query,close,initial,save,copy}:{
 page:Page;query:Partial<Batch>;close:()=>void;initial:"main"|"detail"|"missing";save:()=>void;copy:(t:TableData,head:boolean)=>void
}){
 const missing=initial==="missing",detail=initial==="detail"
 const [offset,set]=useState(0)
 const [rows,show]=useState<Hit[]>([])
 const [copied,message]=useState("")
 const [error,fail]=useState("")
 const size=100
 const main=page.main??[],labels=query.returnColumns??[]
 const table={headers:page.mainHeaders??[],rows:main.map(r=>[
  String(r.inputRow),r.raw,({blank:"空行",none:"未命中",one:"唯一命中",many:"多条命中"})[r.status],String(r.count),
  ...labels.map((_,i)=>r.output[i]??""),r.duplicate?"是":"否",r.matched,r.note
 ])}
 useEffect(()=>{
  if(!detail)return
  let live=true
  engine<Page>("batch",{...query,part:"detail",offset,limit:size,revision:page.revision,dbId:page.dbId}).then(p=>{if(live)show(p.items)}).catch(e=>fail(String(e)))
  return ()=>{live=false}
 },[offset])
 const total=detail?page.detailCount??0:main.length
 return <Modal title={missing?"未命中清单":detail?"按序明细":"回填表"} close={close} wide>
  {missing?<><textarea readOnly rows={10} value={page.unmatchedKeywords?.join("\n")}/><button className="primary" onClick={()=>copy({headers:["未命中"],rows:page.unmatchedKeywords!.map(x=>[x])},false)}>复制未命中项</button></>:<>
   <p>仅唯一命中写入回填列。空行、重复项和原始序号均保留。<span className="accent" role="status">{copied||"单击结果值即可复制。"}</span></p>
   {error&&<p className="error">{error}</p>}
   <div className="previewtable"><table><thead><tr>{(detail?["原序号","来源","工作表","记录"]:table.headers).map((x,i)=><th key={i}>{x}</th>)}</tr></thead>
    <tbody>{(detail?rows.map(h=>[String(h.inputRow),h.file,h.sheet,h.values.join("　")]):table.rows.slice(offset,offset+size)).map((r,i)=><tr key={i}>{r.map((v,j)=>{
     const clickable=(detail?j===3:j>=4&&j<4+labels.length)&&!!v.trim()
     return <td key={j} title={v} className={clickable?"copy-value":""} onClick={clickable?e=>{
      if(e.ctrlKey||e.shiftKey||e.altKey||e.metaKey||e.detail>1)return
      void copyText(v).then(()=>message("已复制单元格")).catch(e=>fail(String(e)))
     }:undefined}>{v}</td>
    })}</tr>)}</tbody>
   </table></div>
   <div className="buttons"><small>共 {total} 条</small><button disabled={!offset} onClick={()=>set(offset-size)}>上一页</button><button disabled={offset+size>=total} onClick={()=>set(offset+size)}>下一页</button><div className="grow"/>
    {!detail&&<><button onClick={()=>copy(table,true)}>复制主表</button><button onClick={()=>copy({headers:labels,rows:table.rows.map(r=>r.slice(4,4+labels.length))},false)}>只复制回填列</button></>}
    <button className="primary" onClick={save}>下载{detail?"按序明细":"回填表"}（{total} 行）</button>
   </div></>}
 </Modal>
}
import {useEffect} from "react"
export function CustomCopy({pref,patch,close,table,apply}:PrefProps&{table:TableData;apply:(c:CopySpec)=>void}){
 const [spec,set]=useState<CopySpec>(pref.templates[0]??{name:"",pattern:"",separator:"，"})
 const [template,toggle]=useState(!!spec.pattern)
 const placeholders=/\{\{([^{}]+)\}\}/g
 const missing=distinct(Array.from(spec.pattern.matchAll(placeholders),m=>m[1]).filter(n=>!table.headers.includes(n)))
 const preview=table.rows.slice(0,3).map(row=>template?spec.pattern.replace(placeholders,(_,k)=>row[table.headers.indexOf(k)]??""):row.join(spec.separator)).join("\n")
 const next=template?spec:{...spec,pattern:""}
 return <Modal title="自定义复制" close={close}>
  <div className="stack">
   <div className="line"><Pick label="载入模板" values={pref.templates.map(t=>t.name)} set={s=>{const t=pref.templates.find(c=>c.name===s);if(t){set(t);toggle(!!t.pattern)}}}/>
    <Tick label="使用模板" v={template} change={toggle}/></div>
   {template?<textarea value={spec.pattern} placeholder="{{合同编号}} / {{客户全称}}" onChange={e=>set({...spec,pattern:e.target.value})}/>:<Text value={spec.separator} onChange={s=>set({...spec,separator:s})} placeholder="自定义分隔符"/>}
   <p>可选列　{table.headers.join(" · ")}</p>
   {template&&missing.length>0&&<p className="warn">以下字段将留空　{missing.join("、")}</p>}
   <pre className="path">{preview}</pre>
   <div className="line"><Text value={spec.name} onChange={s=>set({...spec,name:s})} placeholder="本库模板名称"/>
    <button disabled={!spec.name.trim()} onClick={()=>patch({templates:[next,...pref.templates.filter(t=>t.name!==spec.name)]})}>保存模板</button>
    <button className="icon" title="删除模板" disabled={!pref.templates.some(t=>t.name===spec.name)} onClick={()=>patch({templates:pref.templates.filter(t=>t.name!==spec.name)})}><Trash2/></button>
   </div>
  </div>
  <div className="buttons"><button className="primary" disabled={template&&!spec.pattern} onClick={()=>apply(next)}><Copy/>复制 {table.rows.length} 行</button></div>
 </Modal>
}
