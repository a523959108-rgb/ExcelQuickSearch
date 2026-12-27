import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {ChevronUp,ChevronDown,FileDown,GripVertical,LoaderCircle,Save,Trash2} from 'lucide-react'
import {Modal} from './Chrome'
import {address,isSplitSource,num,type Hit,type ExportSource,type ColumnRestore} from './data'
import './ExportDialog.css'

type Source=Pick<ExportSource,"id"|"label"|"warning"|"filteredOut">&{rows?:Hit[]|(()=>Promise<Hit[]>),args?:object,total?:number}
type Props={sources:Source[],restoreColumns?:(restore:ColumnRestore)=>void,source:boolean,close:()=>void,onSaved:(path:string,count:number)=>void}
type Settings={format:'xlsx'|'csv',merged:boolean,extras:string[],order:Record<string,string[]>,rename:Record<string,Record<string,string>>,names:Record<string,string>,mergedName:string}
type Template={name:string,settings:Settings}
type Group={id:string,name:string,count:number,headers:string[],sample:Hit[]}
type Preview={groups:Group[],first:{record:Hit,group:string}[],stamp:string,total:number,hasKeywords:boolean,hasNotes:boolean,stale:number}
const api=<T,>(op:string,args:object={})=>invoke<T>('parser_cmd',{op,args})
const extras=['来源文件','工作表','表块','原始坐标','命中关键词','来源状态','备注','原序号']
const xlsxDataRows=1_048_575
function extra(h:Hit,name:string) {
 return [h.file,h.sheet,isSplitSource(h)?'':h.block,h.row?address(h):'',h.matchedKeywords.join('、'),h.stale?'旧版本':h.state==='ok'?'正常':h.state,h.note,h.inputRow][extras.indexOf(name)]
}
const defaults=():Settings=>({format:'xlsx',merged:false,extras:[],order:{},rename:{},names:{},mergedName:'查询总表'})
const include=(values:string[],s:string)=>values.includes(s)?values.filter(x=>x!==s):[...values,s]
function previewData(p:Preview,g:Group,s:Settings){
 const mappings=new Map<string,Map<string,string>>()
 const titles=new Set<string>()
 let problem=''
 for(const a of p.groups){
   const selected=s.order[a.id]??a.headers
   const fields=new Map<string,string>()
   mappings.set(a.id,fields)
   if(!selected.length)problem='请在「'+a.name+'」中至少选择一列'
   for(const h of selected){
     const name=(Object.hasOwn(s.rename[a.id]??{},h)?s.rename[a.id][h]:h).trim()
     if(!name||fields.has(name))problem='「'+a.name+'」有空白或重名列头，请修改'
     fields.set(name,h)
     if(s.merged||g===a)titles.add(name)
   }
 }
 const cols=[...titles]
 for(const field of s.extras){
   let name=field
   while(titles.has(name))name+='_来源'
   titles.add(name)
 }
 const rows=(s.merged?p.first:g.sample.map(record=>({record,group:g.id}))).map(({record:r,group})=>{
   const m=mappings.get(group)!
   return [...cols.map(col=>r.values[r.headers.indexOf(m.get(col)??'')]??''),...s.extras.map(k=>extra(r,k))]
 })
 return {problem,titles:[...titles],rows}
}

export function ExportDialog({sources,source,close,onSaved,restoreColumns}:Props) {
 const [idx,setIdx]=useState(0)
 const [group,setGroup]=useState(0)
 const [tick,reload]=useState(0)
 const [data,setData]=useState<{preview:Preview,payload:object,protected:boolean,filteredOut?:number}>()
 const [s,set]=useState(defaults)
 const [name,rename]=useState('')
 const [templates,setTemplates]=useState<Template[]>([])
 const [busy,setBusy]=useState('')
 const [written,setWritten]=useState(0)
 useEffect(()=>{
    if(busy!=='正在导出')return
    let live=true
    setWritten(0)
    const timer=window.setInterval(()=>{api<number>('export_progress').then(n=>{if(live)setWritten(n)}).catch(()=>{})},450)
    return ()=>{live=false;window.clearInterval(timer)}
 },[busy])
 const [error,setError]=useState('')
 const [hint,setHint]=useState('')
 // Invalidate the previous selection and payload in the same render as the
 // scope switch. A rapid save must never export the previous (wider) range.
 const chooseSource=(next:number)=>{
   if(next===idx||next<0)return
   setData(undefined);setIdx(next)
 }
 const src=sources[idx]
 const warning=src?.warning
 const filteredOut=typeof src?.filteredOut==='number'?src.filteredOut:data?.filteredOut
 const alignment=(src?.args as {alignment?:{status:string,uniqueTargets:boolean,checks?:unknown[]}}|undefined)?.alignment
 const resultName=alignment?(alignment.status==='different'?'核对差异':'批量比对'):
  src?.id==='main'?'回填表':src?.id==='detail'?'按序明细':
  src?.id==='all'&&(src.args as {mode?:string}|undefined)?.mode==='reconcile'?'命中明细':'查询结果'
 const patch=(changes:Partial<Settings>)=>{set({...s,...changes});setHint('')}
 useEffect(()=>{
    api<Template[]>('export_templates').then(setTemplates).catch(e=>setError(String(e)))
 },[])
 useEffect(()=>{
    if(!src)return
    let live=true
    setData(undefined);setGroup(0);setError('');setHint('');rename('')
    if(src.warning?.blocked){setBusy('');return}
    setBusy(src.id==='detail'?'正在核对明细行数，超过 200 万行需分批导出':'正在统计全部数据')
    void (async()=>{
      try{
        const excluded=typeof src.filteredOut==='function'?await src.filteredOut():src.filteredOut
        if(!live)return
        const rows=src.args?undefined:typeof src.rows==='function'?await src.rows():src.rows
        if(!live)return
        const payload=src.args?{args:src.args}:{rows}
        const p=await api<Preview>('export_preview',payload)
        if(!live)return
        const settings=defaults()
        const detail=src.id==='detail'
        settings.extras=[...(source&&src.id!=='main'?extras.slice(0,4):[]),...(p.hasKeywords?['命中关键词']:[]),
          ...(p.hasNotes||src.label.includes('图钉')?['备注']:[]),...(detail?['原序号']:[])]
        settings.order=Object.fromEntries(p.groups.map(g=>[g.id,g.headers]))
        set(settings);setData({preview:p,payload,protected:!!rows?.some(h=>h.memoryOnly),filteredOut:excluded})
      }catch(e){if(live)setError(String(e))}
      finally{if(live)setBusy('')}
    })()
    return ()=>{live=false}
 },[src?.id,tick])
 const p=data?.preview
 const g=p?.groups[group]
 const order=g?(s.order[g.id]??g.headers):[]
 const table=g&&p?previewData(p,g,s):undefined
 const reorder=(cols:string[])=>{if(g)patch({order:{...s.order,[g.id]:cols}})}
 const move=(from:number,to:number)=>{
   const list=order.slice()
   if(from<0||from>=list.length||to<0||to>=list.length)return
   list.splice(to,0,...list.splice(from,1));reorder(list)
 }
 const apply=(name:string)=>{
   const t=templates.find(x=>x.name===name)
   if(!t||!p)return
   rename(name)
   const a=t.settings
   const order:Settings['order']={}
   const skipped:string[]=[]
   for(const x of p.groups){
      const planned=a.order[x.id]
      if(!planned){skipped.push(x.name+' 未匹配，沿用界面列');order[x.id]=x.headers;continue}
      for(const col of planned)if(!x.headers.includes(col))skipped.push(x.name+' 缺少 '+col)
      order[x.id]=planned.filter(col=>x.headers.includes(col))
   }
   if(Object.keys(a.order).some(id=>!p.groups.some(x=>x.id===id)))skipped.push('模板中有未找到的表头组')
   set({...a,order,...(alignment?{extras:[],merged:false}:{})});setHint(skipped.length?skipped.join('，'):'已应用模板「'+name+'」')
 }
 const update=async(op:string)=>{
   setError('');setHint('')
   try{
     setTemplates(await api<Template[]>(op,{name:name.trim(),settings:s}))
     setHint(op==='export_save'?'模板已保存在当前资料库':'已删除模板')
     if(op==='export_remove')rename('')
   }catch(e){setError(String(e))}
 }
 const save=async()=>{
   if(!data||warning?.blocked)return
   setBusy('正在导出');setError('')
   try{
     const out=await invoke<{path:string,count:number}|null>('export_book',{request:{...data.payload,stamp:data.preview.stamp,settings:s,format:s.format,fileName:resultName+'.'+s.format}})
     if(out){onSaved(out.path,out.count);close()}
   }catch(e){setError(String(e))}
   finally{setBusy('')}
 }
 const cancel=()=>{void api('export_cancel').catch(e=>setError(String(e)))}
 const csv=s.format==='csv'
 const grouping=(src?.args as {groupBy?:string}|undefined)?.groupBy
 const splitLabel=grouping==='union'?'按当前合并列导出':(grouping==='sheet'?'按来源':'按表头')+(csv?'分文件':'分工作表')
 const existing=templates.some(t=>t.name===name.trim())
 return <Modal title={resultName==='查询结果'?'下载为新表格':'下载'+resultName} close={()=>{if(busy)cancel();close()}}>
 <div className="eqs-export">
   <div className="line">
    <label>数据范围<select value={idx} disabled={!!busy} onChange={e=>chooseSource(+e.target.value)}>
      {sources.map((x,i)=><option key={x.id} value={i}>{x.label}</option>)}
    </select></label>
    <label>文件格式<select value={s.format} onChange={e=>patch({format:e.target.value as Settings['format']})}>
      <option value="xlsx">Excel 工作簿 (.xlsx)</option><option value="csv">CSV (.csv)</option>
    </select></label>
    {!alignment&&<select aria-label="多表合并方式" value={s.merged?'merge':'split'} onChange={e=>patch({merged:e.target.value==='merge'})}>
      <option value="split">{splitLabel}</option><option value="merge">按列名合并总表</option>
    </select>}
    <span className="grow"/>{p&&<b className="accent">共 {num(p.total)} 行</b>}
   </div>
   {alignment&&p&&p.total>xlsxDataRows&&<p className="warn" role="status">
    当前筛选有 {num(p.total)} 行，{csv?'直接用 Excel 打开 CSV 可能只显示部分行。':'XLSX 将拆成 '+num(Math.ceil(p.total/xlsxDataRows))+' 张工作表。'}
    {alignment.uniqueTargets?'建议缩小主表筛选范围，分批导出。':'建议先按目标行汇总，或缩小主表筛选范围后分批导出。'}
   </p>}
   {!!filteredOut&&<div className="line warn" role="status">
    <span>有 {num(filteredOut)} 行已选数据被筛选隐藏，{src.id.endsWith('-visible')?'本次不导出这些行。':'本次仍会导出这些行。'}</span>
    {!src.id.endsWith('-visible')&&sources.some(x=>x.id===src.id+'-visible')&&
      <button className="bare accent" disabled={!!busy} onClick={()=>chooseSource(sources.findIndex(x=>x.id===src.id+'-visible'))}>仅下载已选且通过筛选的行</button>}
   </div>}
   {warning&&<div className="line warn" role={warning.blocked?'alert':'status'}>
    <p className="grow">{warning.message}</p>
    {warning.restore&&restoreColumns&&<button disabled={!!busy} onClick={()=>restoreColumns(warning.restore!)}>{warning.restore.label}</button>}
   </div>}
   {p&&g&&table&&<div className="ex-layout">
     <div className="ex-fields">
       <label>表头组<select className="grow" value={group} onChange={e=>setGroup(+e.target.value)}>
         {p.groups.map((a,i)=><option key={a.id} value={i}>{i+1}. {a.name} · {num(a.count)} 行</option>)}
       </select></label>
       <div className="line"><h3 className="grow">导出列 · {order.length} / {g.headers.length}</h3>
         <button className="bare" onClick={()=>{patch({order:{...s.order,[g.id]:g.headers},rename:{...s.rename,[g.id]:{}}})}}>恢复默认</button>
       </div>
       <div className="ex-list">
         {[...order,...g.headers.filter(h=>!order.includes(h))].map((h,i)=>{
           const active=i<order.length
           return <div key={h} className="line" onDragOver={e=>e.preventDefault()} onDrop={e=>{e.preventDefault();move(order.indexOf(e.dataTransfer.getData('text/eqs-export-column')),i)}}>
             <span className="ex-grip" draggable={active} onDragStart={e=>e.dataTransfer.setData('text/eqs-export-column',h)}><GripVertical/></span>
             <label className="grow" title={h}><input type="checkbox" checked={active} onChange={()=>reorder(include(order,h))}/><span className="clip">{h}</span></label>
             <input className="ex-alias" placeholder="输出列名" aria-label={h+' 的输出列名'} value={Object.hasOwn(s.rename[g.id]??{},h)?s.rename[g.id][h]:h} disabled={!active}
               onChange={e=>patch({rename:{...s.rename,[g.id]:{...s.rename[g.id],[h]:e.target.value}}})}/>
             <button className="icon" title="上移" disabled={!active||!i} onClick={()=>move(i,i-1)}><ChevronUp/></button>
             <button className="icon" title="下移" disabled={!active||i+1===order.length} onClick={()=>move(i,i+1)}><ChevronDown/></button>
           </div>
         })}
       </div>
       <small>{alignment?'拖动或使用上下箭头调整导出列顺序。':'拖动调整列序。合表时，输出列名相同的字段会对齐。'}</small>
     </div>
     <div className="ex-detail">
       <div className="line">
         {!csv&&<label className="grow">工作表名<input className="grow" value={s.merged?s.mergedName:s.names[g.id]??g.name}
           onChange={e=>s.merged?patch({mergedName:e.target.value}):patch({names:{...s.names,[g.id]:e.target.value}})}/></label>}
         <strong>共 {num(s.merged?p.total:g.count)} 行 × {table.titles.length} 列 · 预览 {table.rows.length} 行</strong>
       </div>
       <div className="ex-table">
         <table><thead><tr>{table.titles.map(h=><th key={h} title={h}>{h}</th>)}</tr></thead>
         <tbody>{table.rows.map((row,i)=><tr key={i}>{row.map((v,j)=><td key={j} title={String(v??'')}>{v}</td>)}</tr>)}</tbody></table>
       </div>
       {alignment?<p>将导出当前筛选的全部页。{alignment.uniqueTargets
        ?(alignment.checks?.length?'同一目标行只导出一次，保留首条符合筛选的主表行和核对结果。':'同一目标行只导出一次。')
        :'同一主键匹配多条时，逐条保留。'}{!csv&&'核对数据按文本写入，保留前导零。'}</p>:<div className="line ex-extra"><h3>附加列</h3>
         {extras.map(h=><label key={h}><input type="checkbox" checked={s.extras.includes(h)} onChange={()=>patch({extras:include(s.extras,h)})}/>{h}</label>)}
       </div>}
       <p>{csv?'CSV 使用 UTF-8 BOM，疑似公式前加单引号。保留长编号请使用 XLSX。'+(!s.merged&&p.groups.length>1?'同目录自动追加 _2、_3 等序号。':''):
          '首行冻结并启用筛选。仅导出已存的公式值，自动处理表名重名、非法字符及超长工作表。'}</p>
     </div>
   </div>}
   {data&&!data.protected&&<div className="line ex-templates">
     <select aria-label="套用模板" value="" onChange={e=>apply(e.target.value)}><option value="">套用已存模板</option>
       {templates.map(t=><option key={t.name} value={t.name}>{t.name}</option>)}
     </select>
     <input className="grow" placeholder="模板名称" maxLength={80} value={name} onChange={e=>rename(e.target.value)}/>
     <button disabled={!name.trim()||!!table?.problem||!!busy} onClick={()=>void update('export_save')}><Save/>{existing?'更新模板':'保存模板'}</button>
     {existing&&<button onClick={()=>void update('export_remove')}><Trash2/>删除</button>}
   </div>}
   {hint&&<p role="status">{hint}</p>}
   {p&&src.id==='main'&&<p>按原序保留空行、重复输入及未命中项。多条命中请核对明细，缺列与空值见「回填说明」。</p>}
   {p&&resultName==='命中明细'&&<p>仅包含筛选后命中的来源行，未命中项请在「回填表」中查看。</p>}
   {p&&src.id==='detail'&&<p>明细按输入顺序展开，重复关键词会重复列出命中行。单次最多导出 200 万行。</p>}
   {!!p?.stale&&<p>含 {p.stale} 条旧版记录，请核实来源状态。</p>}
   {(error||table?.problem||!sources.length)&&<div className="line"><p className="error grow" role="alert">{error||table?.problem||'请先选择要导出的数据'}</p>{error&&<button disabled={!!busy} onClick={()=>reload(tick+1)}>重新预览</button>}</div>}
   <div className="line ex-actions">
     <span className="grow">{busy?<span className="line"><LoaderCircle className="spin"/>{busy}… {written>0&&p?num(written)+" / "+num(p.total)+" 行":""}</span>:<small>导出的文件不继承库加密。请选择新文件名，已有文件会保留。</small>}</span>
     <button onClick={busy?cancel:close}>{busy?'取消任务':'取消'}</button>
     <button className="primary" disabled={!data||!!busy||!!table?.problem||warning?.blocked} onClick={()=>void save()}><FileDown/>另存为 {s.format.toUpperCase()}</button>
   </div>
 </div>
 </Modal>
}
