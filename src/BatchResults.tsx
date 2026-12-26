import {detailFields} from "./selectionColumns"
import {useEffect,useMemo,useState} from "react"
import {ArrowLeft,Download} from "lucide-react"
import {Modal} from "./Chrome"
import {address,copyText,engine,sheetLabel,type Query,type Hit,type Page,type TableData} from "./data"
import {reviewLabels,reviewRows,reviewTable,type ReviewFilter} from "./batchReview"

export type ReviewSubset={inputRows:number[];label:string}
type Props={
 columns:Record<string,string[]>;page:Page;query:Query;close:()=>void;initial:"main"|"detail"|"missing";disabled:boolean
 save:(part:"main"|"detail",subset?:ReviewSubset)=>void;copy:(t:TableData,head:boolean)=>void
}
const size=100
const tips:Partial<Record<ReviewFilter,string>>={
 review:"包含多条命中、未命中、空行和唯一命中但有缺列或空值的行",
 duplicate:"同一关键词再次出现的行，与其他状态可重叠",
 incomplete:"唯一命中，所选回填列缺失或值为空"
}

export function BatchResults({columns,page,query,close,initial,save,copy,disabled}:Props){
 const [filter,select]=useState<ReviewFilter>("all")
 const [offset,setOffset]=useState(0)
 const [ordinal,drill]=useState<number>()
 const [start,setStart]=useState(0)
 const [items,show]=useState<Hit[]>()
 const [copied,message]=useState("")
 const [error,fail]=useState("")
 const groups=useMemo(()=>reviewRows(page.main??[]),[page.main])
 const detail=initial==="detail"||ordinal!==undefined
 const target=ordinal===undefined?undefined:groups.all[ordinal-1]
 const rows=groups[filter],labels=query.returnColumns??[],headers=page.mainHeaders??[]
 const total=detail?(target?.count??page.detailCount??0):rows.length
 const index=detail?start:offset
 const preview=detail?undefined:reviewTable(headers,rows.slice(offset,offset+size),labels)
 function navigate(n:number,newOrdinal=ordinal){
  fail("");message("");show(undefined);setStart(n);drill(newOrdinal)
 }
 function choose(k:ReviewFilter){select(k);setOffset(0);fail("");message("")}
 function download(){
  if(!total||disabled)return
  if(detail)save("detail",target?{inputRows:[target.inputRow],label:"原序号 "+target.inputRow+" 的明细 · "+total+" 行"}:undefined)
  else save("main",filter==="all"?undefined:{inputRows:rows.map(r=>r.inputRow),label:"回填表 · "+reviewLabels[filter]+" · "+total+" 行"})
 }
 useEffect(()=>{
  if(!detail)return
  let live=true
  show(undefined);fail("")
  engine<Page>("batch",{...query,part:"detail",inputRows:ordinal===undefined?undefined:[ordinal],offset:start,limit:size,revision:page.revision,dbId:page.dbId})
   .then(p=>{if(live)show(p.items)}).catch(e=>{if(live)fail(String(e))})
  return ()=>{live=false}
 },[detail,ordinal,start,page,query])
 function cell(v:string,key:number,prefix=""){
  const copyable=!!v.trim()
  return <td key={key} title={prefix+v} className={copyable?"copy-value":""} onClick={copyable?e=>{
   if(e.ctrlKey||e.shiftKey||e.altKey||e.metaKey||e.detail>1||window.getSelection()?.toString())return
   void copyText(v).then(()=>message("已复制单元格")).catch(e=>fail(String(e)))
  }:undefined}>{v}</td>
 }
 if(initial==="missing")return <Modal title="未命中清单" close={close}>
  <p>已去重，共 {page.unmatchedKeywords?.length} 个词。{query.withinQuery&&"限定条件「"+query.withinQuery+"」。"}{query.filters?.length?"已应用结果筛选。":""}</p>
  <textarea readOnly rows={10} value={page.unmatchedKeywords?.join("\n")}/>
  <div className="buttons"><button className="primary" disabled={disabled} onClick={()=>copy({headers:["未命中"],rows:(page.unmatchedKeywords??[]).map(x=>[x])},false)}>复制未命中项</button></div>
 </Modal>
 return <Modal title={detail?"按序明细":"回填表"} close={close} wide>
  <div className="batch-review">
   {target&&<div className="line"><button onClick={()=>{drill(undefined);setStart(0);message("");fail("")}}><ArrowLeft/>返回回填表</button>
    <strong className="clip" title={target.raw}>原序号 {target.inputRow}　{target.raw}</strong><span>共 {total} 条明细</span></div>}
   {!detail&&<div className="line review-tabs" role="group" aria-label="按回填状态筛选">
    {(Object.keys(reviewLabels) as ReviewFilter[]).map(k=><button key={k} title={tips[k]} aria-pressed={k===filter}
      className={k===filter?"active":""} disabled={!groups[k].length} onClick={()=>choose(k)}>{reviewLabels[k]} {groups[k].length}</button>)}
   </div>}
   <p>{detail?"每个输入位置单独列出来源记录。":"仅唯一命中自动回填。重复输入从第二次计数。"}
    {query.withinQuery&&<span className="warn">限定条件「{query.withinQuery}」。</span>}
    {query.dedup==="row"&&<span className="warn">命中数已按整行去重。</span>}
    {query.filters?.length?<span className="warn">已应用结果筛选，命中数按筛选后计算。</span>:null}
    <span className="accent" role="status">{copied||"单击单元格复制原值。"}</span>
   </p>
   {error&&<p className="error">{error}</p>}
   <div className="previewtable" key={filter+"-"+ordinal+"-"+index}>
    {detail?<table><thead><tr><th>原序号</th><th>原词</th><th>来源文件</th><th>工作表</th><th>位置</th><th>字段与原值</th></tr></thead>
     <tbody>{!items&&!error&&<tr><td colSpan={6}>正在读取明细…</td></tr>}
      {items?.map((h,i)=><tr key={i}>
       {cell(String(h.inputRow),0)}{cell(groups.all[(h.inputRow??0)-1]?.raw??"",1)}{cell(h.file,2,h.path+"\n")}{cell(sheetLabel(h),3)}{cell(address(h),4)}
       <td className="batch-fields">{detailFields(h,columns).map(({name,value},j)=>{
        return <button className="bare" key={j} disabled={!value.trim()} title={name+"　"+value}
          onClick={()=>void copyText(value).then(()=>message("已复制「"+name+"」")).catch(e=>fail(String(e)))}>
          <small>{name}</small><span>{value.trim()?value:"（空）"}</span></button>
       })}</td></tr>)}</tbody>
    </table>:preview&&<table>
     <thead><tr>{preview.headers.map((x,i)=><th key={i}>{x}</th>)}<th className="batch-links">来源明细</th></tr></thead>
     <tbody>{preview.rows.map((r,i)=>{
      const row=rows[offset+i]
      return <tr key={row.inputRow}>{r.map((v,j)=>cell(v,j))}
       <td className="batch-links">{row.count>0&&<button className="bare accent" aria-label={"查看原序号 "+row.inputRow+" 的 "+row.count+" 条明细"} onClick={()=>navigate(0,row.inputRow)}>查看 {row.count} 条</button>}</td>
      </tr>
     })}</tbody>
    </table>}
   </div>
   {!detail&&<small className="batch-note">{filter==="all"?"":"当前只看「"+reviewLabels[filter]+"」。"}粘回原表请用「只复制回填列」，始终按全部 {groups.all.length} 行原序保留空位，不含表头。</small>}
   <div className="buttons">
    <small>{total?index+1:0}–{Math.min(total,index+size)} / {total}</small>
    <button disabled={!index} onClick={()=>detail?navigate(start-size):setOffset(offset-size)}>上一页</button>
    <button disabled={index+size>=total} onClick={()=>detail?navigate(start+size):setOffset(offset+size)}>下一页</button>
    <div className="grow"/>
    {!detail&&<>
     <button disabled={disabled||!total} onClick={()=>copy(reviewTable(headers,rows,labels),true)}>{filter==="all"?"复制主表":"复制筛选行"}（{total}）</button>
     <button disabled={disabled||!labels.length} onClick={()=>copy(reviewTable(headers,groups.all,labels,true),false)}>只复制回填列（全部 {groups.all.length} 行）</button>
    </>}
    <button className="primary" disabled={disabled||!total} onClick={download}><Download/>下载{detail?"明细":filter==="all"?"回填表":"筛选行"}（{total} 行）</button>
   </div>
  </div>
 </Modal>
}
