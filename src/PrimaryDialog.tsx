import {useMemo,useState} from "react"
import {KeyRound,X} from "lucide-react"
import {Modal} from "./Chrome"
import {Tick} from "./Control"
import {type Source,type Query,type SheetRef} from "./data"

const keyOf=(s:SheetRef)=>JSON.stringify([s.fileId,s.sheet])
export function scopedCatalog(catalog:Source[],q:Query) {
 const ids=new Set(q.sheetScope?.map(keyOf))
 return catalog.filter(s=>(!ids.size||ids.has(keyOf(s)))&&(!q.workspaceId||q.workspaceId===s.workspaceId)
  &&(!q.fileId||q.fileId===s.fileId)&&(!q.sheet||q.sheet===s.sheet)&&(!q.block||q.block===s.block))
}

export function PrimaryDialog({query,catalog,close,apply}:{
 query:Query;catalog:Source[];close:()=>void;apply:(q:Query)=>void
}){
 const [fields,setFields]=useState(query.primaryFields??[])
 const [main,select]=useState(query.primarySource?keyOf(query.primarySource):"")
 const [filter,search]=useState("")
 const [merge,toggle]=useState(query.groupBy==="union"||!query.primaryFields?.length)
 const {books,columns}=useMemo(()=>{
  const books=new Map<string,Source[]>(), byField=new Map<string,Set<string>>()
  for(const src of scopedCatalog(catalog,query)){
   const key=keyOf(src)
   if(!books.has(key))books.set(key,[])
   books.get(key)!.push(src)
   for(const col of src.headers){
    if(!byField.has(col))byField.set(col,new Set())
    byField.get(col)!.add(key)
   }
  }
  const columns=Array.from(byField,([name,ids])=>({name,n:ids.size})).sort((a,b)=>b.n-a.n)
  return {books,columns}
 },[query,catalog])
 const compatible=(blocks:Source[])=>blocks.some(b=>fields.every(c=>b.headers.includes(c)))
 const candidates=[...books].filter(([,blocks])=>compatible(blocks))
 const labels=new Map<string,number>()
 for(const [,[s]] of candidates){
  const label=s.file+" / "+s.sheet
  labels.set(label,(labels.get(label)??0)+1)
 }
 const ref=candidates.find(([id])=>main===id)?.[1][0]
 const shown=columns.filter(c=>c.name.toLowerCase().includes(filter.trim().toLowerCase()))
 function remove(name:string){setFields(fields.filter(n=>n!==name))}
 function confirm(){
  const groupBy=merge?"union":query.groupBy
  apply({...query,expandPrimary:undefined,primaryFields:fields,primarySource:ref?{fileId:ref.fileId,sheet:ref.sheet}:undefined,
   groupBy,sort:undefined,filters:groupBy===query.groupBy?query.filters:undefined,dedup:undefined})
 }
 return <Modal title="主字段对照" close={close}>
  <p>勾选一个或多个同名字段。比如按客户编码对照，能看出同一编码下客户名称的差异。缺少主字段或值为空的行单独保留。</p>
  <div className="stack compare-settings">
   <div className="line"><strong>主字段</strong><small className="grow">按勾选顺序排列</small><small>可对照 {candidates.length} / {books.size} 张表</small></div>
   {!!fields.length&&<div className="wrap">{fields.map(name=><button key={name} className="active" onClick={()=>remove(name)}><KeyRound/>{name}<X/></button>)}</div>}
   <input className="txt" aria-label="查找主字段" placeholder="查找字段名" value={filter} onChange={e=>search(e.target.value)}/>
   <div className="field-options">{shown.map(({name,n})=><label key={name} title={name}>
    <input type="checkbox" checked={fields.includes(name)} onChange={e=>e.target.checked?setFields([...fields,name]):remove(name)}/>
    <span className="grow clip">{name}</span><small>{n} 张表</small>
   </label>)}
   {!shown.length&&<small>当前范围内没有匹配的字段</small>}</div>
   <label><strong>优先显示的主表</strong> <small>可选</small></label>
   <select aria-label="优先显示的主表" value={main} onChange={e=>select(e.target.value)}>
    <option value="">不指定主表，仅按主字段排列</option>
    {main&&!ref&&<option disabled value={main}>原主表不在范围内或缺少主字段，请重选</option>}
    {candidates.map(([key,[s]])=>{
     const label=s.file+" / "+s.sheet
     return <option key={key} value={key} title={s.path}>{label}{labels.get(label)!>1?"　("+s.path+")":""}</option>
    })}
   </select>
   {query.groupBy!=="union"&&<Tick label="切换到全部合并展示，让相同主字段的明细相邻" v={merge} change={toggle}/>}
   {fields.length>0&&candidates.length<2&&<small className="warn">至少两张表包含全部主字段时，才能跨表对照。</small>}
  </div>
  <p>默认只对照当前命中。可在结果栏按主字段补齐同一范围的其他明细。以同组第一条主表记录为准，标黄其他表有差异的同名列。应用后关闭去重、清除排序{merge&&query.groupBy!=="union"?"和原分组筛选":""}，保留每条明细。</p>
  <div className="buttons">
   <button disabled={!query.primaryFields?.length} onClick={()=>apply({...query,expandPrimary:undefined,primaryFields:undefined,primarySource:undefined})}>清除对照</button>
   <div className="grow"/><button onClick={close}>取消</button>
   <button className="primary" disabled={!fields.length||!candidates.length||!!main&&!ref} onClick={confirm}>应用对照</button>
  </div>
 </Modal>
}
