import {useState,useEffect,useRef} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {ChevronLeft,ChevronRight,MousePointer2,Plus,RotateCcw,Trash2} from 'lucide-react'
import {Modal} from './Chrome'
import {engine,basename} from './data'
import './SheetEditor.css'

type Block={sheet:string,blockKey:string,firstCol:number,lastCol:number,headerRow:number,lastRow:number,depth:number,businessKeyColumns:string[],extendRows?:boolean}
type Detected=Block&{rows:number,headers:string[],meta:{manual:boolean,warnings:string[]}}
type Rules={blocks?:Block[],encoding?:string,delimiter?:string,includeHidden?:boolean,indexFormula?:boolean}
type Page={sheet:string,sheets:{name:string,hidden:boolean}[],hidden:boolean,top:number,left:number,bottom:number,right:number,
  firstRow:number,firstCol:number,cells:string[][],blocks:Detected[],warnings:string[],hiddenRows:number[],hiddenCols:number[]}
type Review={sheet:string,block:string,headers:string[],rows:number,incomplete:number,duplicates:number}
type Props={path:string,sheet:string,close:()=>void,onRefresh:()=>void}
const api=<T,>(op:string,args:object={})=>invoke<T>('parser_cmd',{op,args})
const letters=(n:number)=>{let v='';while(n>0){n--;v=String.fromCharCode(65+n%26)+v;n=Math.floor(n/26)}return v}
const inside=(b:Block,r:number,c:number)=>r>=b.headerRow&&r<=b.lastRow&&c>=b.firstCol&&c<=b.lastCol
const simple=({sheet,blockKey,headerRow,depth,firstCol,lastCol,lastRow,businessKeyColumns,extendRows}:Block):Block=>
  ({sheet,blockKey,headerRow,depth,firstCol,lastCol,lastRow,businessKeyColumns,extendRows})
function position(s:string){
 const match=/^([A-Z]{1,3})(\d+)$/i.exec(s.trim())
 if(match)return [Number(match[2]),[...match[1].toUpperCase()].reduce((n,c)=>26*n+c.charCodeAt(0)-64,0)]
}
export function SheetEditor({path:initial,sheet,close,onRefresh}:Props){
 const [files,setFiles]=useState<string[]>([])
 const [path,setPath]=useState(initial)
 const [original,setOriginal]=useState<Rules>({})
 const [rules,setRules]=useState<Rules>({})
 const [page,setPage]=useState<Page>()
 const [blocks,setBlocks]=useState<Block[]>([])
 const [focus,setFocus]=useState(0)
 const [jump,setJump]=useState('A1')
 const [busy,setBusy]=useState(false)
 const [error,setError]=useState('')
 const [status,setStatus]=useState('')
 const [dirty,setDirty]=useState(false)
 const [checked,setChecked]=useState<Review[]>([])
 const [needsCheck,setNeedsCheck]=useState(false)
 const drag=useRef<number[]>()
 const id=useRef(0)
 const token=useRef(0)
 const table=useRef<HTMLDivElement>(null)
 const edited=(opts:Rules=rules,items=blocks):Rules=>({...opts,blocks:[...(opts.blocks??[]).filter(b=>b.sheet!==page?.sheet),...items.map(simple)]})
 const current=()=>dirty?edited():rules
 const load=async(p:string,name:string,opts:Rules,top=1,left=1,keep=false)=>{
    const t=++token.current
    setBusy(true);setError('');setChecked([]);setStatus('')
    try{
      const got=await api<Page>('preview',{path:p,sheet:name,rules:opts,top,left})
      if(t!==token.current)return
      setPage(got);setRules(opts);setDirty(false);setNeedsCheck(false)
      setBlocks(got.blocks.map(b=>({...simple(b),extendRows:opts.blocks?.find(x=>x.sheet===got.sheet&&x.blockKey===b.blockKey)?.extendRows??(b.lastRow===got.bottom)})))
      setFocus(i=>keep?Math.min(i,Math.max(0,got.blocks.length-1)):0)
      setJump(letters(got.left)+got.top)
      table.current?.scrollTo(0,0)
    }catch(e){if(t===token.current)setError(String(e))}
    finally{if(t===token.current)setBusy(false)}
 }
 const changeFile=async (p:string)=>{
    const t=++token.current
    setPath(p);setBusy(true);setPage(undefined);setBlocks([]);setDirty(false);setError('');setRules({});setNeedsCheck(false)
    try{
      const data=await api<{fileId:number,rules:Rules}>('load',{path:p})
      if(t!==token.current)return
      id.current=data.fileId;setOriginal(data.rules);setRules(data.rules)
      await load(p,p===initial?sheet:'',data.rules)
    }catch(e){if(t===token.current){setError(String(e));setBusy(false)}}
 }
 useEffect(()=>{
    let live=true
    api<string[]>('files').then(list=>{
      if(!live)return
      setFiles(list)
      if(!list.length)setError('没有可编辑的来源，请先添加文件夹并同步。')
      else if(initial&&!list.includes(initial))setError('该来源不可用，请重新选择文件。')
      else void changeFile(initial||list[0])
    }).catch(e=>setError(String(e)))
    return()=>{live=false;token.current++}
 },[])
 const update=(list:Block[])=>{setBlocks(list);setDirty(true);setNeedsCheck(true);setChecked([]);setStatus('');setError('')}
 const patch=(o:Partial<Block>,keepKey=false)=>{
    update(blocks.map((b,i)=>i!==focus?b:{...b,...o,businessKeyColumns:keepKey?(o.businessKeyColumns??b.businessKeyColumns):[]}))
 }
 const adjust=(opt:Partial<Rules>)=>{
    if(opt.blocks){setDirty(false);setBlocks([])}setRules({...rules,...opt});setNeedsCheck(true);setStatus('');setChecked([])
 }
 const recheck=async()=>{
    const opts=current()
    setError('');setBusy(true)
    try{
      const reviews=await engine<Review[]>('review',{fileId:id.current,rules:opts})
      await load(path,page?.sheet??'',opts,page?.top,page?.left,true)
      setChecked(reviews)
      setStatus('已核对 '+reviews.length+' 个表块，请检查行数与识别字段。')
    }catch(e){setError(String(e))}finally{setBusy(false)}
 }
 const save=async()=>{
    setBusy(true);setError('')
    try{
      await api('save',{path,before:original,rules:current()})
      onRefresh();close()
    }catch(e){setError(String(e))}finally{setBusy(false)}
 }
 const b=blocks[focus]
 const sample=page?.blocks.find(x=>x.blockKey===b?.blockKey)
 const csv=/\.csv$/i.test(path)
 const go=(top:number,left:number)=>load(path,page?.sheet??'',current(),top,left,true)
 const draw=(r:number,c:number)=>{
    if(!drag.current||!page)return
    const [a,d]=drag.current
    const bounds={headerRow:Math.min(a,r),lastRow:Math.max(a,r),firstCol:Math.min(c,d),lastCol:Math.max(c,d),extendRows:false}
    if(!b){update([{sheet:page.sheet,blockKey:'表块 1',...bounds,depth:1,businessKeyColumns:[]}]);return}
    patch({...bounds,depth:Math.min(b.depth,bounds.lastRow-bounds.headerRow+1)})
 }
 const overlapping=blocks.some((x,i)=>blocks.slice(i+1).some(y=>x.headerRow<=y.lastRow&&y.headerRow<=x.lastRow&&x.firstCol<=y.lastCol&&y.firstCol<=x.lastCol))
 const invalid=overlapping||blocks.some(x=>!x.blockKey.trim()||x.firstCol>x.lastCol||x.headerRow>x.lastRow||x.depth>x.lastRow-x.headerRow+1)
 const reset=()=>{
    const target=page?.sheet
    const opts=target?{...rules,blocks:rules.blocks?.filter(x=>x.sheet!==target)}:{}
    void load(path,target??'',opts)
 }
 return <Modal title="修正表头与表块" close={()=>{if(!busy)close()}}>
  <div className="sheet-edit">
    <div className="line">
      <select aria-label="来源文件" className="grow" title={path} value={path} disabled={busy} onChange={e=>void changeFile(e.target.value)}>
        {!files.includes(path)&&<option value={path}>选择来源文件</option>}
        {files.map(p=><option key={p} value={p}>{basename(p)}　{p}</option>)}
      </select>
      {page&&<select aria-label="工作表" value={page.sheet} disabled={busy||invalid} onChange={e=>void load(path,e.target.value,current())}>
        {page.sheets.map(s=><option key={s.name} value={s.name}>{s.name}{s.hidden?'（隐藏）':''}</option>)}
      </select>}
      <button disabled={busy||!path} onClick={reset}><RotateCcw/>恢复自动识别</button>
    </div>
    <div className="line">
      {csv?<><label>编码<select value={rules.encoding||'auto'} onChange={e=>adjust({encoding:e.target.value})}>
       <option value="auto">自动</option><option value="utf-8">UTF-8</option><option value="gb18030">GB18030 / GBK</option>
      </select></label><label>分隔符<select value={rules.delimiter||','} onChange={e=>adjust({delimiter:e.target.value,blocks:[]})}>
        <option value=",">逗号</option><option value={'\t'}>制表符</option><option value=";">分号</option><option value="|">竖线</option>
      </select></label></>:<>
        <label><input type="checkbox" checked={!!rules.includeHidden} onChange={e=>adjust({includeHidden:e.target.checked})}/>包含隐藏工作表</label>
        <label><input type="checkbox" checked={!!rules.indexFormula} onChange={e=>adjust({indexFormula:e.target.checked})}/>同时索引公式文字</label>
      </>}
      <span className="grow"/>
      <small>仅修改此文件的索引规则，原表保持只读</small>
    </div>
    {page&&<div className="se-main">
      <div className="se-left">
        <div className="line">
          <input aria-label="跳至坐标" className="se-coord" value={jump} onChange={e=>setJump(e.target.value)} onKeyDown={e=>{if(e.key==='Enter'){const p=position(jump);if(p)void go(p[0],p[1]);else setError('请输入 A1 形式的坐标')}}}/>
          <button disabled={busy||!position(jump)} onClick={()=>{const p=position(jump)!;void go(p[0],p[1])}}>定位</button>
          <small className="grow">共 {page.bottom} 行 · {page.right} 列</small>
          <button className="icon" title="上一页" disabled={busy||page.top<=1} onClick={()=>void go(Math.max(1,page.top-20),page.left)}><ChevronLeft/></button>
          <span>{page.top}–{page.top+page.cells.length-1}</span>
          <button className="icon" title="下一页" disabled={busy||page.top+20>page.bottom} onClick={()=>void go(page.top+20,page.left)}><ChevronRight/></button>
        </div>
        <div ref={table} className="se-grid">
          <table><thead><tr><th></th>{page.cells[0]?.map((_,i)=><th key={i}>{letters(page.left+i)}{page.hiddenCols.includes(page.left+i)&&' · 隐藏'}</th>)}</tr></thead>
            <tbody>{page.cells.map((row,i)=>{
              const n=page.top+i
              return <tr key={n}><th>{n}{page.hiddenRows.includes(n)&&' 隐'}</th>{row.map((v,j)=>{
                const c=page.left+j
                const mark=blocks.findIndex(x=>inside(x,n,c))
                const style=mark===-1?'':(mark===focus?'se-current':'se-other')+(n<blocks[mark].headerRow+blocks[mark].depth?' se-head':'')
                return <td key={c} title={v} className={style} onPointerDown={e=>{if(e.button===0&&!busy){drag.current=[n,c];e.preventDefault()}}}
                  onPointerEnter={e=>{if(e.buttons===1&&drag.current)draw(n,c)}} onPointerUp={()=>{drag.current=undefined;if(mark>=0)setFocus(mark)}}>{v}</td>
              })}</tr>
            })}</tbody>
          </table>
        </div>
        <small className="line"><MousePointer2/>单击切换表块，拖框重设当前范围。绿色为表头，浅色为数据。</small>
      </div>
      <div className="se-side">
        <div className="line">
          <select className="grow" aria-label="当前表块" value={focus} onChange={e=>setFocus(Number(e.target.value))}>
            {blocks.map((x,i)=><option key={i} value={i}>{x.blockKey} · {letters(x.firstCol)}{x.headerRow} 至 {letters(x.lastCol)}{x.lastRow}</option>)}
          </select>
          <button className="icon" aria-label="添加表块" title="添加表块后，在左侧框选范围" onClick={()=>{
            const row=Math.min(page.bottom,(b?.lastRow||page.firstRow)+1)
            update([...blocks,{sheet:page.sheet,blockKey:'表块 '+(blocks.length+1),headerRow:row,depth:1,lastRow:page.bottom,firstCol:page.firstCol,lastCol:page.right,businessKeyColumns:[]}])
            setFocus(blocks.length)
          }}><Plus/></button>
          <button className="icon" disabled={blocks.length<2} aria-label="移除当前表块" title="移除当前表块" onClick={()=>{update(blocks.filter((_,i)=>i!==focus));setFocus(0)}}><Trash2/></button>
        </div>
        {b&&<>
          <label>表块名称<input className="grow" value={b.blockKey} onChange={e=>patch({blockKey:e.target.value},true)}/></label>
          <div className="se-numbers">
            {([['firstCol','起始列'],['lastCol','结束列'],['headerRow',b.depth?'表头行':'起始行'],['lastRow','末行'],['depth','表头层数']] as const)
            .map(([k,title])=><label key={k}>{title}<input type="number" min={k==='depth'?0:1} value={b[k]} onChange={e=>patch({[k]:Number(e.target.value),...(k==='lastRow'?{extendRows:false}:{})})}/></label>)}
            <small>0 表示无表头</small>
          </div>
          <label><input type="checkbox" checked={!!b.extendRows} onChange={e=>patch({extendRows:e.target.checked},true)}/>随新增记录延伸至表尾</label>
          <h3>识别字段 · 可组合多列</h3>
          <div className="se-fields">
            {sample?.headers.map(k=><label key={k}><input type="checkbox" checked={b.businessKeyColumns.includes(k)} onChange={e=>patch({businessKeyColumns:e.target.checked?[...b.businessKeyColumns,k]:b.businessKeyColumns.filter(x=>x!==k)},true)}/>{k}</label>)}
          </div>
          {!sample&&<small>请先预览新表头，再选识别字段。</small>}
          {sample?.meta.warnings.map(x=><p key={x}>{x}</p>)}
          {checked.filter(x=>x.sheet===b.sheet&&x.block===b.blockKey).map(x=><div key={x.block} className="accent">{x.rows} 行{b.businessKeyColumns.length>0&&' · 空键 '+x.incomplete+' 行 · 重复 '+x.duplicates+' 行'}</div>)}
        </>}
      </div>
    </div>}
    {error&&<div className="error" role="alert">{error}</div>}
    {page?.hidden&&!rules.includeHidden&&<div>本工作表处于隐藏状态，开启“包含隐藏工作表”后方可检索。</div>}
    <div className="line">
      <span className="grow">{busy?'正在读取并检验表块…':invalid?(overlapping?'表块发生重叠，请修正范围':'请检查表块名称、范围与层数'):status||page?.warnings.join(' · ')||(needsCheck?'规则已修改，请先预览。':'')}</span>
      <button disabled={!path||busy||invalid} onClick={()=>void recheck()}>预览并核对</button>
      <button className="primary" disabled={!page||busy||invalid||needsCheck} onClick={()=>void save()}>保存并重建索引</button>
    </div>
  </div>
 </Modal>
}
