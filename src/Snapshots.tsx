import {useState} from "react"
import {Pin, PanelTop, PanelRight, Maximize2, Minimize2, LayoutGrid, Table, ListChecks, Trash2, ArrowLeftRight, X, FolderPlus, CheckCheck, ExternalLink, SquarePen, Copy, KeyRound, FolderOpen, AlertTriangle} from "lucide-react"
import {Modal} from "./Chrome"
import {Text,Tick,Pick} from "./Control"
import type {SnapshotFieldMapping} from "../contracts/ipc"
import {hasMissingSnapshotFields,snapshotFields,snapshotReview} from "./snapshotFields"
import {Results,type Board} from "./Results"
import {sheetLabel,splitOrdinal,isSplitSource,engine,loadSnapshotCandidates,copyText,getValue,unitName,distinct,address,type Compare,type Hit,type Area,type Kind,type Patch,type UI,type Page} from "./data"

const places={top:"顶部停靠",right:"右侧分屏",full:"全屏对照",fold:"折叠"}
export const areaLabel={pin:"图钉",collection:"收集",result:"结果"}
type Basic={close:()=>void;problem:(s:string)=>void;notify:(s:string)=>void}
export type OpenSource=(hit:Hit,area:Area,suite?:"excel"|"wps"|"system"|"folder")=>void
export function Detail({hit,area,close,open,pin,collect,edit,keys,problem,notify,refresh}:Basic&{
 hit:Hit;area:Area;open:OpenSource;pin:()=>void;collect:()=>void;edit:()=>void;keys:()=>void;refresh:()=>void
}){
 const snapshot=area!=="result",split=isSplitSource(hit)
 const [note,set]=useState(hit.note),[group,type]=useState(hit.groupName)
 const [error,fail]=useState("")
 const [suite,pick]=useState("")
 const location=hit.path+" / "+sheetLabel(hit)+" · "+address(hit)
 const copy=(value:string)=>copyText(value).then(()=>{close();notify("已复制到剪贴板")}).catch(e=>fail(String(e)))
 const metadata=hit.meta??{}
 async function save(){
  try{await engine("edit",{id:hit.id,note,groupName:group.trim()});close();refresh();notify("快照已更新")}catch(e){fail(String(e))}
 }
 return <Modal title={snapshot?areaLabel[area]+"快照":"记录详情"} close={close} drawer>
  <strong>{hit.file}</strong>
  <p className="path">{location}</p>
  {split?<p>仅手动刷新。{splitOrdinal}</p>:<p>原表第 {hit.row} 行　{metadata.physicalRow&&"物理起始行 "+metadata.physicalRow}　{metadata.hidden&&"原表隐藏行"}</p>}
  {hit.stale&&<p className="warn">{snapshot&&hasMissingSnapshotFields(hit)?"已选字段有缺失，请核对对应列后再复制或导出。":"显示的是上次可用版本。请先核对来源。"}</p>}
  {hit.reasons?.length>0&&<p>命中原因　{hit.reasons.join("、")}</p>}
  {(metadata.warnings??[]).map((s:string,i:number)=><p className="warn" key={i}><AlertTriangle/> {s}</p>)}
  <div className="wrap">
   {!split&&<><select value={suite} onChange={e=>pick(e.target.value)} aria-label="单次打开方式"><option value="">默认应用</option><option value="excel">Excel</option><option value="wps">WPS</option><option value="system">系统关联</option></select>
   <button onClick={()=>{close();open(hit,area,suite as Parameters<OpenSource>[2]||undefined)}}><ExternalLink/>打开原表</button>
   <button className="icon" title="打开文件夹" onClick={()=>{close();open(hit,area,"folder")}}><FolderOpen/></button></>}
   <button className="icon" title="复制位置" onClick={()=>copy(location)}><Copy/></button>
   {!snapshot&&<><button onClick={pin}><Pin/>{hit.pinned?"查看图钉":"固定此行"}</button><button onClick={collect}><FolderPlus/>加入收集</button>
    {!split&&<><button onClick={edit}><SquarePen/>修正表头</button><button onClick={keys}><KeyRound/>识别字段</button></>}</>}
  </div>
  {hit.meta?.visibleOnly&&<small>仅原表可见区域 · 已将隐藏列的内容留空</small>}
  {snapshot&&<div className="stack pad">
   <small>快照时间　{new Date(hit.capturedMs).toLocaleString()}</small>
   <label>分组<Text value={group} onChange={type}/></label>
   <label>备注<Text value={note} onChange={set}/></label>
   <button disabled={!group.trim()} onClick={save}>保存备注和分组</button>
  </div>}
  {error&&<p className="error">{error}</p>}
  {metadata.primaryLocation&&<p>对照主表　{metadata.primaryLocation}</p>}
  {!!metadata.differentColumns?.length&&<p className="warn">与主表不同的字段　{metadata.differentColumns.join("、")}</p>}
  <dl className="details">{hit.headers.map((key,i)=><div key={i} className="line">
   <div className="grow">
    <dt className={metadata.differentColumns?.includes(key)?"warn":""}>{key}　{metadata.hiddenCols?.includes(i)&&"隐藏列"} {metadata.inherited?.includes(i)&&"合并继承"}</dt>
    <dd>{hit.values[i]||"—"}</dd>
    {metadata.differentColumns?.includes(key)&&<dd className="warn">主表值　{metadata.primaryValues?.[key]||"（空）"}</dd>}
    {metadata.raw?.[i]!=null&&metadata.raw[i]!==hit.values[i]&&<p>原始值　{String(metadata.raw[i])}</p>}
    {metadata.formulas?.[i]&&<p>公式　{metadata.formulas[i]}</p>}
   </div>
   <button className="icon" title={"复制 "+key} disabled={!hit.values[i]} onClick={()=>copy(hit.values[i])}><Copy/></button>
  </div>)}</dl>
 </Modal>
}
export function Differences({items,pref,close}:{items:Hit[];pref:UI;close:()=>void}){
 const [transpose,flip]=useState(true),[changed,filter]=useState(false),[alias,map]=useState(false),[base,pick]=useState(0)
 function names(hit:Hit){
  const list=hit.headers.map(h=>alias?pref.aliases.filter(a=>(!a.fileId||a.fileId===hit.fileId)&&(!a.sheet||a.sheet===hit.sheet)&&(!a.block||a.block===hit.block)&&(!a.workspaceId||a.workspaceId===hit.workspaceId)&&a.columns.includes(h)).sort((a,b)=>Number(!!b.block)-Number(!!a.block))[0]?.name??h:h)
  return list.map((c,i)=>list.indexOf(c)!==list.lastIndexOf(c)?c+" / "+hit.headers[i]:c)
 }
 const labels=items.map(names)
 const value=(i:number,c:string)=>items[i].values[labels[i].indexOf(c)]
 const columns=distinct(labels.flat()).filter(c=>!changed||items.some((_,i)=>value(i,c)!==value(base,c)))
 function cell(i:number,c:string){
  const v=value(i,c),ref=value(base,c),row=items[i],b=items[base],index=labels[i].indexOf(c),other=labels[base].indexOf(c)
  const delta=v&&ref&&row.types[index]==="number"&&b.types[other]==="number"&&unitName(row,index)===unitName(b,other)?Number(v.replace(/,/g,""))-Number(ref.replace(/,/g,"")):NaN
  return <td key={i+"-"+c} className={v!==ref?"diff":""} title={v}>{v===undefined?"字段不存在":v||"空值"}{delta!==0&&Number.isFinite(delta)?"　("+ (delta>0?"+":"")+delta.toLocaleString()+")":""}</td>
 }
 const origins=items.map(h=>h.file+" · "+h.sheet+" · "+address(h))
 return <Modal title="逐字段对照" close={close} wide>
  <div className="wrap pad">
   <select value={base} onChange={e=>pick(+e.target.value)}>{origins.map((x,i)=><option value={i} key={i}>基准　{x}</option>)}</select>
   <Tick label="按字段转置" v={transpose} change={flip}/><Tick label="只看差异" v={changed} change={filter}/><Tick label="按别名对齐" v={alias} change={map}/>
  </div>
  <div className="previewtable"><table>
   <thead><tr><th>对照</th>{(transpose?origins:columns).map((s,i)=><th key={i} title={s}>{s}</th>)}</tr></thead>
   <tbody>{transpose?columns.map(k=><tr key={k}><th>{k}</th>{items.map((_,i)=>cell(i,k))}</tr>):items.map((h,i)=><tr key={h.id}><th>{origins[i]}</th>{columns.map(c=>cell(i,c))}</tr>)}</tbody>
  </table></div>
  {!columns.length&&<p>选中记录的字段值一致。</p>}
 </Modal>
}
function FindReplacement({before,dbId,revision,choose}:{before:Hit;dbId:string;revision:number;choose:(h:Hit)=>void}){
 const [text,type]=useState(""),[pending,wait]=useState(false),[error,fail]=useState("")
 const [found,set]=useState<{page:Page;offset:number;query:string}>()
 const limit=10
 async function run(offset=0,query=text){
  if(pending)return
  wait(true);fail("")
  try{
   const page=await loadSnapshotCandidates({id:before.id,dbId,query,revision,limit,offset})
   set({page,offset,query})
  }catch(e){set(undefined);fail(String(e))}finally{wait(false)}
 }
 if(isSplitSource(before))return null
 if(!before.fileId||before.state==="missing")return <p>请恢复来源文件并同步后重新关联。</p>
 return <details>
  <summary>从原工作表重新关联</summary>
  {before.meta?.visibleOnly&&<small>沿用快照范围，仅查找原表可见的行和列。</small>}
  <form className="line pad" onSubmit={e=>{e.preventDefault();void run()}}>
   <input className="grow" aria-label="查找候选记录" value={text} onChange={e=>type(e.target.value)} placeholder="输入新编号、客户名称或留空浏览本表"/>
   <button disabled={pending}>{pending?"正在查找…":"查找记录"}</button>
  </form>
  {error&&<p className="error">{error}</p>}
  {found&&<><div className="previewtable"><table><tbody>
   {found.page.items.filter(h=>h.fileId===before.fileId&&h.sheet===before.sheet).map(h=><tr key={h.id}>
    <td>{!isSplitSource(h)&&h.block+" · "}{address(h)}</td><td>{h.values.filter(Boolean).slice(0,5).join(" / ")}</td>
    <td><button disabled={pending} onClick={()=>choose(h)}>对照此行</button></td>
   </tr>)}
  </tbody></table></div>
  <div className="line pad"><small className="grow">本工作表匹配 {found.page.total} 行</small>
   <button disabled={pending||!found.offset} onClick={()=>run(found.offset-limit,found.query)}>上一页</button>
   <button disabled={pending||!found.page.hasMore} onClick={()=>run(found.offset+limit,found.query)}>下一页</button>
  </div></>}
 </details>
}
type FieldChoices=Map<string,string|null>
function MissingFields({plan,choices,update,candidate,pending}:{
 plan:ReturnType<typeof snapshotFields>;choices:FieldChoices;update:(next:FieldChoices)=>void;candidate:Hit;pending:boolean
}){
 const {missing,available,used,count,mappings}=plan
 if(!missing.length)return null
 function choose(from:string,value:string){
  const next=new Map(choices)
  if(!value)next.delete(from)
  else next.set(from,value==="drop"?null:available[Number(value)])
  update(next)
 }
 return <fieldset className="pad" style={{minWidth:0}} disabled={pending}>
  <legend className="warn">已选字段有变化</legend>
  <small>请为缺失的字段选择对应列。保留同名字段，未选的新列不会加入复制或导出。</small>
  {missing.map(from=>{
   const to=choices.get(from)
   const value=to===undefined?"":to===null?"drop":String(available.indexOf(to))
   return <label className="line" key={from}>
    <span className="clip" title={from}>{from}</span>
    <select aria-label={from+" 的对应字段"} value={value} onChange={e=>choose(from,e.target.value)}>
     <option value="">请选择对应列</option>
     {available.map((name,i)=><option key={name} value={i} disabled={used.has(name)&&to!==name}>{name}</option>)}
     <option value="drop">移除此字段</option>
    </select>
    {to&&<small className="clip grow" title={getValue(candidate,to)}>最新值　{getValue(candidate,to)||"（空）"}</small>}
   </label>
  })}
  {mappings.length===missing.length&&<small className={count?"":"warn"} role="status">
   {count?"更新后保留 "+count+" 个交付字段":"请至少保留一个交付字段，或关闭窗口保留原快照。"}
  </small>}
 </fieldset>
}

export function CheckList({records,checks,close,refresh,open,dbId,revision}:Basic&{records:Hit[];checks:Compare[];refresh:(before:Hit,next:Hit,mappings:SnapshotFieldMapping[])=>void;open:OpenSource;dbId:string;revision:number}){
 const [done,mark]=useState<number[]>([]),[error,fail]=useState("")
 const [picked,choose]=useState<Record<number,Hit>>({})
 const [asking,confirm]=useState<string>()
 const [choices,setChoices]=useState<Record<string,FieldChoices>>({})
 const [pending,busy]=useState(false)
 async function apply(check:Compare,before:Hit,candidate:Hit,fieldMappings:SnapshotFieldMapping[]){
  const id=check.id+"-"+candidate.id
  if(asking!==id){confirm(id);return}
  busy(true);fail("")
  try{
   await engine("refresh",{id:check.id,candidateId:candidate.id,manual:snapshotReview(before,check).manual,dbId,revision,fieldMappings})
   mark(old=>[...old,check.id]);refresh(before,candidate,fieldMappings)
  }catch(e){fail(String(e))}finally{busy(false);confirm(undefined)}
 }
 return <Modal title="核对原表最新值" close={close} wide busy={pending}>
  <p>仅核对最近同步的版本。位置、金额或识别字段变化时，请确认新记录无误再替换快照。</p>
  {error&&<p className="error">{error}</p>}
  {checks.map(ch=>{
   const before=records.find(h=>h.id===ch.id)
   if(!before)return null
   const {manual,repair,label,action}=snapshotReview(before,ch)
   const candidates=picked[ch.id]?[picked[ch.id]]:ch.candidates
   return <div className="review" key={ch.id}>
    <strong>{before.file} · {before.sheet} · {address(before)}　</strong>
    <span className={done.includes(ch.id)||ch.status==="unchanged"&&!repair?"accent":"warn"}>{done.includes(ch.id)?"已更新":label}</span>
    <p>{ch.reason} {ch.changedColumns?.join("、")}</p>
    {!done.includes(ch.id)&&manual&&<FindReplacement before={before} dbId={dbId} revision={revision} choose={h=>{confirm(undefined);choose(prev=>({...prev,[ch.id]:h}))}}/>}
    {!done.includes(ch.id)&&candidates.map(c=>{
     const id=ch.id+"-"+c.id
     const selected=choices[id]??new Map<string,string|null>()
     const plan=snapshotFields(before,c.headers,selected)
     return <details key={c.id} open={candidates.length===1}>
     <summary>候选　{c.sheet} · {address(c)}　{c.values.slice(0,3).join(" / ")}</summary>
     {isSplitSource(before)&&before.path!==c.path&&<p className="path">快照原路径　{before.path}<br/>当前核对路径　{c.path}</p>}
     {ch.status==="reordered"&&<p className="path">快照列顺序　{before.headers.join(" → ")}<br/>最新列顺序　{c.headers.join(" → ")}</p>}
     <div className="previewtable"><table><thead><tr><th>字段</th><th>快照 · {address(before)}</th><th>最新 · {address(c)}</th></tr></thead>
      <tbody>{distinct([...before.headers,...c.headers]).map(k=>{
       const old=before.values[before.headers.indexOf(k)],next=c.values[c.headers.indexOf(k)]
       return <tr key={k}><th>{k}</th><td>{old??"字段不存在"}</td><td className={old===next?"":"diff"}>{next??"字段不存在"}</td></tr>
      })}</tbody>
     </table></div>
     <MissingFields plan={plan} choices={selected} candidate={c} pending={pending} update={next=>{
      confirm(undefined);setChoices(old=>({...old,[id]:next}))
     }}/>
     <div className="buttons">
      <button disabled={pending} onClick={()=>{close();open(c,"result")}}>打开候选行</button>
      {action&&<button className="primary" disabled={pending||!plan.ready} onClick={()=>apply(ch,before,c,plan.mappings)}>
       {asking===id?"确认替换当前快照":action}
      </button>}
     </div>
    </details>})}
   </div>
  })}
 </Modal>
}
export function Snapshots({board,all,group,choose,filter,onFilter,refresh,check,close,enabled}:{
 board:Board;all:Hit[];group:string;choose:(s:string)=>void;filter:string;onFilter:(s:string)=>void;refresh:()=>void;check:(h:Hit[])=>void;close:()=>void;enabled:boolean
}){
 const {items,area,choice,pick,pref,patch,problem}=board,pins=area==="pin",layout=pref.layout
 const [cards,toggle]=useState(false),[details,show]=useState<"compare"|"clear"|"list">()
 const [name,type]=useState(group)
 const closeDialog=()=>show(undefined)
 const selected=items.filter(h=>choice.ids.includes(h.id))
 const missing=items.filter(h=>h.stale&&hasMissingSnapshotFields(h))
 const options=distinct([...(pins?[]:pref.lists),...all.map(h=>h.groupName)].filter(Boolean))
 async function run(op:string,args:object){try{await engine(op,args);refresh();closeDialog()}catch(e){problem(String(e))}}
 function reorder(h:Hit,target:Hit){
  const ids=all.map(h=>h.id)
  const from=ids.indexOf(h.id),to=ids.indexOf(target.id)
  if(from<0||to<0||from===to)return
  ids.splice(from,1)
  ids.splice(to,0,h.id)
  void run("reorder",{ids})
 }
 async function rename(){
  try{
   for(const h of all.filter(h=>h.groupName===group))await engine("edit",{id:h.id,groupName:name.trim()})
   patch({lists:distinct([...pref.lists.filter(n=>n!==group),name.trim()])});choose(name.trim());refresh();closeDialog()
  }catch(e){problem(String(e))}
 }
 const side=pins&&layout==="right"
 function resize(e:React.MouseEvent){
  const box=e.currentTarget.parentElement!.getBoundingClientRect()
  const end=(event:MouseEvent)=>patch(side?{pinWidth:Math.round(Math.max(26,Math.min(60,(box.right-event.clientX)*100/(box.right-12))))}:{pinHeight:Math.round(Math.max(160,Math.min(innerHeight*.52,event.clientY-box.top)))})
  window.addEventListener("mouseup",end,{once:true})
 }
 const collapsed=pins&&layout==="fold"
 return <section className={"snap "+(pins?"dock-"+layout:"collected")+(enabled?" active":"")} style={side?{width:pref.pinWidth+"%"}:pins&&layout==="top"?{height:pref.pinHeight}:undefined}>
  <div className="line snaphead">
   {pins?<Pin/>:<FolderPlus/>}<button className="bare accent" onClick={()=>pins?patch({layout:collapsed?"top":"fold"}):close()}>{pins?"图钉对照":"收集清单"} · {all.length}</button>
   <div className="grow"/>
   {pins?([PanelTop,PanelRight,Maximize2,Minimize2].map((Icon,i)=>{
    const key=(Object.keys(places) as (keyof typeof places)[])[i]
    return <button key={key} className={"icon"+(key===layout?" active":"")} title={places[key]} onClick={()=>patch({layout:key})}><Icon/></button>
   })):<button className="icon" title="收起收集区" onClick={close}><X/></button>}
  </div>
  {!collapsed&&<>
   <div className="line snaptools">
    <Pick label={pins?"全部分组":"全部清单"} values={options} value={group} set={choose}/>
    {!pins&&<button className="icon" title="新建或改名清单" onClick={()=>{type(group);show("list")}}><SquarePen/></button>}
    <Text value={filter} onChange={onFilter} placeholder="筛选快照"/>
    <button className="icon" title={cards?"对齐表格":"非空字段卡片"} onClick={()=>toggle(!cards)}>{cards?<Table/>:<LayoutGrid/>}</button>
    <button className="icon" title="全选筛选结果" onClick={()=>pick({ids:items.map(h=>h.id),cells:{}})}><ListChecks/></button>
    <button disabled={selected.length<2} title="比较已选记录" className="icon" onClick={()=>show("compare")}><ArrowLeftRight/></button>
    <button disabled={!items.length} title="核对最新索引值（拆分库依据上次手动刷新）" className="icon" onClick={()=>check(selected.length?selected:items)}><CheckCheck/></button>
    <button disabled={!items.length} title="移除所选或清空分组" className="icon" onClick={()=>show("clear")}><Trash2/></button>
    {!!missing.length&&<button className="bare warn" title="复制或导出前请先核对缺失的已选字段" onClick={()=>check(missing)}><AlertTriangle/>{missing.length} 条缺少已选列，点击核对</button>}
   </div>
   <div className="pinbody">{items.length?<Results {...board} cards={cards} drop={reorder} remove={h=>void run("delete",{ids:[h.id]})}/>:<p>清单为空。可从查询结果选择行或单元格，再点「收集」。</p>}</div>
   {pins&&layout!=="full"&&<span title="拖动调整大小" className="splitter" onMouseDown={resize}/>}
  </>}
  {details==="compare"&&<Differences pref={pref} items={selected} close={closeDialog}/>}
  {details==="clear"&&<Modal title={"移除"+areaLabel[area]+"记录？"} close={closeDialog}>
   <p>将移除{selected.length?"已勾选的 "+selected.length:"当前筛选下全部 "+items.length} 条快照，不影响源表和其他区域。</p>
   <div className="buttons"><button onClick={closeDialog}>取消</button><button className="danger" onClick={()=>run("delete",{ids:(selected.length?selected:items).map(h=>h.id)})}>确认移除</button></div>
  </Modal>}
  {details==="list"&&<Modal title="管理收集清单" close={closeDialog}>
   <Text value={name} onChange={type} placeholder="清单名称"/>
   <div className="buttons">
    {group&&<button disabled={!name.trim()||options.includes(name.trim())} onClick={rename}>重命名 {group}</button>}
    <button className="primary" disabled={!name.trim()||options.includes(name.trim())} onClick={()=>{patch({lists:[...pref.lists,name.trim()]});choose(name.trim());closeDialog()}}>建为新清单</button>
   </div>
  </Modal>}
 </section>
}
