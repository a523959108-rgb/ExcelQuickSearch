import {useMemo,useRef,useState} from "react"
import {Save,Trash2,Search,ChevronDown,X,SlidersHorizontal} from "lucide-react"
import {parseBatch,encodeBatch,inspectBatchColumns,foldBatch,encodeFields,readFields} from "./batchInput"
import {Text,Tick,Pick} from "./Control"
import {distinct,type Batch,type Source,type UI,type Patch} from "./data"
import "./Batch.css"

type Draft={
 raw:string;mode:Batch["mode"];exact:boolean;strict:boolean;tabs:boolean;commas:boolean;semi:boolean;header:boolean
 field:string;returns:string;col:string;name:string
 constraint?:string;keepFilters?:boolean
}
export type BatchDrafts=Map<number,{bound?:string[];value:Draft}>
type Props={
 pref:UI;patch:Patch;close:()=>void;run:(b:Batch,keepFilters:boolean)=>void;initial?:Partial<Batch>;catalog:Source[]
 sourceQuery:string;filterCount:number;sourceName:string;changeScope:()=>void
 drafts:BatchDrafts;tabId:number
}

export function BatchPanel({pref,patch,close,run,initial,catalog,drafts,tabId,sourceQuery,sourceName,filterCount,changeScope}:Props){
 const [draft,change]=useState<Draft>(()=>{
  const saved=drafts.get(tabId)
  if(saved&&saved.bound===initial?.entries)return saved.value
  const mode=initial?.mode??pref.mode
  return {raw:encodeBatch(initial?.entries??[]),mode,exact:initial?.matchMode?initial.matchMode==="exact":mode==="reconcile",
   strict:initial?.columnExact??mode==="reconcile",tabs:false,commas:false,semi:false,header:false,
   field:initial?.columnFilter??"",returns:encodeFields(initial?.returnColumns??[]),col:"",name:""}
 })
 const {raw,mode,exact,strict,tabs,commas,semi,header,field,returns,col,name}=draft
 const within=draft.constraint??sourceQuery
 const keepFilters=filterCount>0&&draft.keepFilters!==false
 function edit(part:Partial<Draft>){
  const value={...draft,...part}
  change(value)
  drafts.set(tabId,{bound:initial?.entries,value})
 }
 const fill=mode==="reconcile"
 const input=useRef<HTMLTextAreaElement>(null),picker=useRef<HTMLSelectElement>(null)
 const fieldBox=useRef<HTMLInputElement>(null),returnBox=useRef<HTMLInputElement>(null)
 const {entries,width,error,pick,first,samples}=useMemo(()=>parseBatch(raw,{fill,column:col,tabs,commas,semi,header}),[raw,fill,col,tabs,commas,semi,header])
 const useful=useMemo(()=>entries.map(s=>foldBatch(s.trim())).filter(Boolean),[entries])
 const {fields:labels,error:labelError}=useMemo(()=>readFields(fill?returns:""),[fill,returns])
 const columns=useMemo(()=>distinct(catalog.flatMap(s=>s.headers)),[catalog])
 const {matched,fieldError,returnError,tables,options}=useMemo(()=>inspectBatchColumns(catalog,pref.aliases,field,strict,labels),[catalog,pref.aliases,field,strict,labels])
 const equal=foldBatch(field.trim()).startsWith("=")
 const missingField=fill&&!field.trim()?"请填写匹配列":fieldError
 const missingReturn=labelError?"回填列"+labelError:fill&&!labels.length?"请添加回填列":returnError
 const inputError=error||(entries.length>10000?"含空行最多 10,000 行，请检查粘贴范围":!useful.length?header&&raw?"已跳过首行，请添加数据":"请粘贴关键词":useful.length>2000?"超过 2,000 项，请拆批":"")
 const invalid=inputError||missingField||missingReturn
 const tip=invalid||(field.trim()?"候选表块 "+tables+" 个 · "+matched.join("、"):"未限定匹配列，将查找所有列")
 const picked=first[pick?+col-1:0]?.trim()
 const suggested=!!picked&&columns.find(h=>foldBatch(h)===foldBatch(picked))
 const preview=entries.slice(0,6).map(v=>v.trim()||"（空）").join(" / ")
 function go(){
  if(invalid){
   const target=inputError?error&&pick?picker:input:missingField?fieldBox:returnBox
   target.current?.focus()
   return
  }
  drafts.set(tabId,{bound:entries,value:draft})
  run({mode,entries,withinQuery:within.trim()||undefined,matchMode:exact?"exact":"contains",columnFilter:field.trim(),columnExact:strict||equal,returnColumns:labels},keepFilters)
 }
 function readList(s:string){
  const saved=pref.batches.find(b=>b.name===s)
  // A saved list is already one logical column without its original header.
  if(saved)edit({name:s,raw:encodeBatch(saved.entries),col:"",header:false,commas:false,semi:false,tabs:false})
 }
 return <div className="batch batch-editor" onKeyDown={e=>{if(e.ctrlKey&&e.key==="Enter"&&!e.nativeEvent.isComposing){e.preventDefault();e.stopPropagation();go()}}}>
  <div className="stack grow">
   <div className="line">
    <select aria-label="批量模式" value={mode} onChange={e=>{
     const next=e.target.value as Batch["mode"]
     edit({mode:next,exact:next==="reconcile",strict:next==="reconcile"});patch({mode:next})
    }}>
     <option value="lookup">查所有相关行</option><option value="reconcile">按原序回填</option>
    </select>
    <small className="clip">{entries.length} 行 · 有效 {useful.length} · 去重 {distinct(useful).length}</small>
    <div className="grow"/>
    <button className="bare" disabled={!raw} onClick={()=>{edit({raw:"",col:"",header:false,name:""});input.current?.focus()}}>清空输入</button>
    <button className="icon" title="收起批量栏" onClick={close}><ChevronDown/></button>
   </div>
   <textarea ref={input} autoFocus spellCheck={false} placeholder="粘贴关键词或 Excel 多列数据。Ctrl + Enter 执行。" value={raw} onChange={e=>edit({raw:e.target.value,...!e.target.value?{col:"",header:false}:{}})}/>
   <div className="line batch-split">
    <span className={!header&&suggested?"warn":""} title={suggested?"首行与库中列名相同，勾选后跳过":"跳过第一条逻辑记录，首条数据记为第 1 行"}>
     <Tick label="首行是列名" v={header} change={v=>edit({header:v})}/>
    </span>
    {pick?<select ref={picker} title="请选择关键词列" aria-label="请选择关键词列" value={+col<=width?col:""} onChange={e=>edit({col:e.target.value})}>
     <option value="">请选择关键词列</option>{Array.from({length:width},(_,i)=>{
      const sample=(header?first[i]:samples[i])?.trim().slice(0,40)
      return <option key={i} value={i+1}>第 {i+1} 列{sample?" · "+sample:""}</option>
     })}
    </select>:!fill&&<Tick label="制表符" v={tabs} change={v=>edit({tabs:v})}/>}
    {!pick&&<><Tick label="逗号" v={commas} change={v=>edit({commas:v})}/><Tick label="分号" v={semi} change={v=>edit({semi:v})}/></>}
    {header&&suggested&&suggested!==field&&<button className="bare accent" title={"用「"+suggested+"」作匹配列"} onClick={()=>edit({field:suggested})}>用作匹配列</button>}
    <small className="clip grow" title={preview}>{!header&&suggested?"首行疑似列名":preview?"预览 "+preview:""}</small>
   </div>
   <div className="line batch-scope">
    <button className="bare accent" title={"选择批量查询范围 · "+sourceName} onClick={changeScope}><SlidersHorizontal/><span className="clip">{sourceName}</span></button>
    <input aria-label="批量限定条件" title="默认沿用单搜条件，仅搜索直接命中的记录。可修改或清空。" className="txt" placeholder="限定条件，如 file:签约 分区:北区" value={within} onChange={e=>edit({constraint:e.target.value})}/>
    {within&&<button className="icon" title="清除批量限定条件" onClick={()=>edit({constraint:""})}><X/></button>}
    {!!filterCount&&<Tick label={"保留 "+filterCount+" 个列筛选"} v={keepFilters} change={v=>edit({keepFilters:v})}/>}
   </div>
  </div>
  <div className="stack grow">
   <div className="line">
    <input list="batch-fields" ref={fieldBox} className="txt grow" value={field} onChange={e=>edit({field:e.target.value})} placeholder={fill?"匹配列（必填）":"限定匹配列（选填）"}/>
    <datalist id="batch-fields">{columns.map(h=><option key={h} value={h}/>)}</datalist>
    <label title={equal?"去掉开头的 = 可切换列名匹配方式":"不勾选时，列名按包含或别名匹配"}><input type="checkbox" checked={strict||equal} disabled={equal} onChange={e=>edit({strict:e.target.checked})}/>精确列名</label>
    <Tick label="整格匹配" v={exact} change={v=>edit({exact:v})}/>
   </div>
   {fill&&<div className="line">
    <input ref={returnBox} className="txt grow" value={returns} onChange={e=>edit({returns:e.target.value})} placeholder="回填列（必填，多列用逗号分隔）" title="按完整列名回填，缺列和空值分别标注"/>
    <select aria-label="添加回填列" value="" disabled={!!labelError||!options.length} onChange={e=>{if(e.target.value)edit({returns:encodeFields([...labels,e.target.value])})}}>
     <option value="">添加回填列</option>
     {options.map(h=><option key={h} disabled={labels.some(v=>foldBatch(v)===foldBatch(h))}>{h}</option>)}
    </select>
   </div>}
   <div className="line"><Pick label="读取清单" values={pref.batches.map(b=>b.name)} set={readList}/><Text value={name} onChange={name=>edit({name})} placeholder="本库清单名"/>
    <button title="保存输入清单" className="icon" disabled={!name.trim()||!!inputError} onClick={()=>patch({batches:[{name:name.trim(),entries},...pref.batches.filter(b=>b.name!==name.trim())]})}><Save/></button>
    <button title="删除同名清单" className="icon" disabled={!pref.batches.some(b=>b.name===name.trim())} onClick={()=>patch({batches:pref.batches.filter(b=>b.name!==name.trim())})}><Trash2/></button>
   </div>
   <div className="line"><small role="status" title={tip} className={"grow clip"+(invalid?" warn":"")}>{tip}</small><button className="primary" disabled={!!invalid} onClick={go}><Search/>执行查询</button></div>
  </div>
 </div>
}
