import {nextScreenId} from "./screenId"
import {useEffect,useRef,useState} from "react"
import {ListFilter,X} from "lucide-react"
import {engine,num,type Group,type Page,type Query,type Rule,type Sort} from "./data"
import {Modal} from "./Chrome"
import {Tick} from "./Control"
import {pickedRule,selectedValues,type Profile} from "./columnValues"
import "./ColumnFilter.css"

type Props={apply:(q:Query)=>void;query:Query;page?:Page;enhancements:string[];column:string;group:string;close:()=>void}
export function Filter({apply,query,page,enhancements,column,group,close}:Props){
 const rest=query.filters??[],prev=rest.find(r=>r.column===column&&r.group===group)
 const [byValue,mode]=useState(!!prev?.values||!!prev?.missing)
 const [text,set]=useState(prev?.values?"":prev?.value??""),[exact,toggle]=useState(!!prev?.exact)
 const [type,choose]=useState<Sort["type"]>(query.sort?.type??"auto")
 const [selected,pick]=useState(()=>selectedValues(prev)),[missing,miss]=useState(!!prev?.missing)
 const [needle,edit]=useState(""),[search,submit]=useState({value:""})
 const [duplicates,show]=useState(false)
 const [stats,display]=useState<Profile>(),[error,fail]=useState("")
 const [review,inspect]=useState(false)
 // Keep the same page revision even when the background counter finishes.
 const scope=useRef({...query,group,column,dbId:page?.dbId??query.dbId,revision:page?.revision??query.revision,
  enhancements:query.entries||query.linkedCell?[]:enhancements})
 useEffect(()=>{
  if(!byValue)return
  const screenId=nextScreenId()
  let live=true,pending=true
  display(undefined);fail("")
  engine<Profile>("profile_values",{...scope.current,screenId,searchValue:search.value}).then(v=>{
   if(live)display(v)
  }).catch(e=>{if(live)fail(String(e))}).finally(()=>pending=false)
  return ()=>{live=false;if(pending)void engine("cancel_screen",{screenId}).catch(()=>{})}
 },[byValue,search])
 function save(rule?:Rule){
  const filters=rest.filter(r=>r.group!==group||r.column!==column)
  if(rule)filters.push(rule)
  apply({...query,filters,filtersLocked:filters.length?query.filtersLocked:undefined});close()
 }
 function check(key:string,label:string,add:boolean){
  const next=new Map(selected)
  if(add)next.set(key,label);else next.delete(key)
  pick(next)
 }
 const items=stats?.items.filter(v=>!duplicates||v.count>1)??[]
 const count=selected.size+Number(missing)
 const dirty=needle.trim()!==search.value
 return <Modal title={"筛选 · "+column} close={close}>
  <div className="column-filter stack">
   <div className="line cf-modes">
    <button aria-pressed={!byValue} className={!byValue?"active":""} onClick={()=>mode(false)}>按条件</button>
    <button aria-pressed={byValue} className={byValue?"active":""} onClick={()=>mode(true)}>按值勾选</button>
    <small>本组全部页面 · 保留其他列条件</small>
   </div>
   {byValue?<div className="stack">
    <form className="line" onSubmit={e=>{e.preventDefault();submit({value:needle.trim()});inspect(false)}}>
     <input type="search" className="txt grow" aria-label="搜索列值" value={needle} onChange={e=>edit(e.target.value)} placeholder="搜全部页的列值，按 Enter 确认"/>
     <button type="submit">搜索列值</button>
     {(needle||search.value)&&<button type="button" className="bare" onClick={()=>{edit("");submit({value:""});inspect(false)}}>清空搜索</button>}
    </form>
    {error?<div role="alert" className="error">{error} <button onClick={()=>submit({...search})}>重试</button></div>
     :!stats?<div className="cf-wait" role="status">正在统计全部页面… 关闭即可取消</div>
     :<>
      <div className="cf-stats" aria-live="polite">
       <div>本组 <strong>{num(stats.total)}</strong> 行　空白 {num(stats.blank)}　{query.visibleOnly?"缺列或隐藏":"缺列"} {num(stats.missing)}</div>
       <div>{search.value?"含「"+search.value+"」":"非空"} {num(stats.matched)} 行 · {stats.capped?"至少 ":""}{num(stats.distinct)} 个不同值
        {stats.duplicates!==null&&" · "+num(stats.duplicates)+" 个值重复"}</div>
      </div>
      <div className="line cf-controls">
       <button className="bare accent" disabled={!items.length} onClick={()=>{const next=new Map(selected);for(const v of items)next.set(v.key,v.label);pick(next)}}>勾选列表 {num(items.length)} 项</button>
       <Tick label="只列出重复值" v={duplicates} change={show}/>
      </div>
      <div className="cf-list" role="group" aria-label="可选列值">
       {!duplicates&&<>
        {(stats.blank>0||selected.has(""))&&<label><input type="checkbox" checked={selected.has("")} onChange={e=>check("","",e.target.checked)}/><em>（空白）</em><b>{num(stats.blank)}</b></label>}
        {(stats.missing>0||missing)&&<label><input type="checkbox" checked={missing} onChange={e=>miss(e.target.checked)}/><em>{query.visibleOnly?"（缺列或原表隐藏）":"（原表没有此列）"}</em><b>{num(stats.missing)}</b></label>}
       </>}
       {items.map(v=><label key={v.key}><input type="checkbox" checked={selected.has(v.key)} onChange={e=>check(v.key,v.label,e.target.checked)}/><span title={v.label}>{v.label}</span><b>{num(v.count)}</b></label>)}
       {!items.length&&<small>{duplicates?"列表中没有重复值":"没有符合的非空值"}</small>}
      </div>
      <small className={dirty||stats.hasMore?"warn":""}>{dirty?"按 Enter 更新候选列表。":stats.capped?"不同值过多，只列部分候选。输入完整值搜索，可优先找到精确项。":stats.hasMore?"仅列 300 项。输入更多字符缩小范围，精确值排在首位。":"按整格匹配，忽略大小写、全半角与首尾空格，保留前导零。"}空白和缺列需单独勾选。</small>
     </>}
    <div className="line cf-controls">
     <button disabled={!count} aria-expanded={review} onClick={()=>inspect(!review)}>{review?"收起":"查看"}已勾 {num(count)} 项</button>
     <button className="bare" disabled={!count} onClick={()=>{pick(new Map());miss(false);inspect(false)}}>清空勾选</button>
    </div>
    {review&&count>0&&<div className="cf-selected">
     {missing&&<button onClick={()=>miss(false)}>缺列<X/></button>}
     {[...selected].map(([key,label])=><button key={key} title={label} onClick={()=>check(key,label,false)}><span>{label||"（空白）"}</span><X/></button>)}
    </div>}
    <div className="buttons"><button onClick={()=>save()}>清除此列条件</button>
     <button disabled={!count||!stats||dirty} className="primary" onClick={()=>save(pickedRule(group,column,[...selected.values()],missing))}>应用筛选</button>
    </div>
   </div>:<form className="stack" onSubmit={e=>{e.preventDefault();save(text?{column,group,exact,value:text}:undefined)}}>
    <input data-initial-focus className="txt" aria-label="输入筛选值" value={text} onChange={e=>set(e.target.value)} placeholder="输入筛选值"/>
    <Tick label="整格匹配" v={exact} change={toggle}/>
    <div className="line"><select aria-label="排序类型" className="grow" value={type} onChange={e=>choose(e.target.value as Sort["type"])}>
     <option value="auto">自动排序</option><option value="number">数字</option><option value="date">日期</option><option value="text">文本</option>
    </select>{[false,true].map(desc=><button type="button" key={String(desc)} onClick={()=>{apply({...query,sort:{column,type,desc}});close()}}>{desc?"降序":"升序"}</button>)}</div>
    <div className="buttons"><button type="button" onClick={()=>save()}>清除此列条件</button><button disabled={!text} type="submit" className="primary">应用筛选</button></div>
   </form>}
  </div>
 </Modal>
}

export function ColumnPicker({columns,active,open,close}:{columns:string[];active:string[];open:(column:string)=>void;close:()=>void}){
 const [term,edit]=useState("")
 const list=columns.filter(c=>c.toLowerCase().includes(term.trim().toLowerCase()))
 const names=new Set(active)
 return <Modal title="选择要筛选的列" close={close}>
  <div className="stack cf-choose">
   <input type="search" className="txt" data-initial-focus value={term} onChange={e=>edit(e.target.value)} aria-label="查找本组列名" placeholder="输入列名，回车打开第一项" onKeyDown={e=>{
    if(!e.nativeEvent.isComposing&&e.key==="Enter"&&list.length){e.preventDefault();open(list[0])}
   }}/>
   <div className="cf-list">{list.slice(0,200).map(name=><button key={name} onClick={()=>open(name)} title={name} className={names.has(name)?"active":"bare"}>
    <span className="clip">{name}</span>{names.has(name)&&<small>已筛选</small>}
   </button>)}
   {!list.length&&<small>没有相符的显示列，请检查列名或显示列设置。</small>}</div>
   {list.length>200&&<small>显示前 200 个，共 {num(list.length)} 个。请输入更多文字缩小范围。</small>}
  </div>
 </Modal>
}

// A fully filtered-out group no longer has a header from which to remove a
// rule. Keep the condition editable and removable outside the results, too.
export function ActiveFilters({query,page,apply,enhancements,canLock}:{query:Query;page?:Page;apply:(q:Query)=>void;enhancements:string[];canLock:boolean}){
 const [editing,show]=useState<Rule>()
 const rules=query.filters??[]
 if(!rules.length)return null
 const groups=new Map<string,Group>(page?.groups.map(g=>[g.key,g]))
 return <div className="line cf-current">
  <ListFilter/><small>{rules.length} 个列筛选</small>
  <div role="group" aria-label="已应用列筛选" className="line grow cf-rules">{rules.map((r,i)=>{
   const g=r.group?groups.get(r.group):undefined
   const source=g?(query.groupBy==="schema"?g.headers.slice(0,3).join(" · "):g.title):r.group?"本组暂无结果":"所有组"
   const condition=r.column+(r.exact||r.values?" = ":" 包含 ")+r.value
   const tip=source+" · "+condition
   return <div className="line" key={JSON.stringify([r.group,r.column])}>
    <button className="bare" disabled={!r.group} aria-label={"编辑筛选 "+tip} title={tip} onClick={()=>show(r)}>
     <small className="clip">{source}</small><span className="clip">{condition}</span>
    </button>
    <button className="bare icon" aria-label={"移除筛选 "+tip} title={"移除 "+tip} onClick={()=>{
     const filters=rules.filter((_,j)=>j!==i)
     apply({...query,filters,filtersLocked:filters.length?query.filtersLocked:undefined})
    }}><X/></button>
   </div>
  })}</div>
  {canLock&&<button className={query.filtersLocked?"active":"bare"} aria-pressed={!!query.filtersLocked} title={query.filtersLocked?"更换关键词时保留筛选，点击解锁":"更换关键词时清除筛选，点击锁定"} onClick={()=>apply({...query,filtersLocked:!query.filtersLocked})}>{query.filtersLocked?"已锁定筛选":"锁定临时筛选"}</button>}
  <button className="bare accent" onClick={()=>apply({...query,filters:[],filtersLocked:undefined,sort:undefined})}>清除筛选与排序<X/></button>
  {editing?.group&&rules.includes(editing)&&<Filter query={query} page={page} group={editing.group} column={editing.column} apply={apply} enhancements={enhancements} close={()=>show(undefined)}/>}
 </div>
}
