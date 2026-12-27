import {useMemo, useRef, useState} from 'react'
import {useVirtualizer} from '@tanstack/react-virtual'
import {ChevronLeft, ChevronRight} from 'lucide-react'
import {Modal} from './Chrome'
import {num} from './data'
import {searchKey} from './splitScope'

export type Period = [string, string]
export function periodText([a,b]:Period) {
  return !a?'全部日期':a===b?a:a+' 至 '+b
}

export function SplitCalendar({dates,period,apply,close}:{
  dates:string[],period:Period,apply:(v:Period)=>void,close:()=>void
}) {
  const months = useMemo(()=>Array.from(new Set(dates.map(x=>x.slice(0,7)))).sort(),[dates])
  const available = useMemo(()=>new Set(dates),[dates])
  const [[a,b],set]=useState<Period>(period)
  const [month,go]=useState(a?.slice(0,7)||months[0])
  const i = months.indexOf(month)
  const first = new Date(month+'-01T00:00:00Z')
  const skip = (first.getUTCDay()+6)%7
  first.setUTCMonth(first.getUTCMonth()+1,0)
  const count = first.getUTCDate()
  const choose=(day:string)=>set(!a||b?[day,'']:day<a?[day,a]:[a,day])
  return <Modal title="选择业务日期" close={close}>
    <div className="line">
      <button className="icon" aria-label="上个有数据的月份" disabled={!i} onClick={()=>go(months[i-1])}><ChevronLeft/></button>
      <select className="grow" aria-label="业务月份" value={month} onChange={e=>go(e.target.value)}>
        {months.map(m=><option key={m}>{m}</option>)}
      </select>
      <button className="icon" aria-label="下个有数据的月份" disabled={i===months.length-1} onClick={()=>go(months[i+1])}><ChevronRight/></button>
      <small>只可选择已有明细的日期</small>
    </div>
    <div className="sd-days">
      {Array.from('一二三四五六日',day=><small key={day}>{day}</small>)}
      {Array.from({length:count},(_,n)=>{
        const day=month+'-'+String(n+1).padStart(2,'0')
        return <button key={day} style={!n?{gridColumnStart:skip+1}:undefined}
          title={day} disabled={!available.has(day)} onClick={()=>choose(day)}
          className={day===a||day===b?'primary':day>a&&day<b?'active':''}>{n+1}</button>
      })}
    </div>
    <p aria-live="polite">{!a?'依次选择起止日期。同一天点两次可只导出当天。':!b?a+' 起，请选择结束日':periodText([a,b])+' · 每位客户在此期间的明细合并导出'}</p>
    <div className="buttons">
      <button className="bare" onClick={()=>apply(['',''])}>清除日期</button><span className="grow"/>
      <button onClick={close}>取消</button>
      <button className="primary" disabled={!a||!b} onClick={()=>apply([a,b])}>应用日期</button>
    </div>
  </Modal>
}

// Values are stable field keys or exact customer names. Look up UI labels
// only when rendering and filtering.
// Filtering changes the scope of bulk actions, never the scope of the eventual export.
export function SplitChecks({items,selected,set,label,grid=false,labels}:{
  items:string[],selected:Set<string>,set:(values:Set<string>)=>void,label:string,grid?:boolean,labels?:Map<string,string>
}) {
  const [filter,search]=useState('')
  const matches=useMemo(()=>{
    const key=searchKey(filter)
    return key?items.filter(x=>searchKey(labels?.get(x)??x).includes(key)):items
  },[items,filter,labels])
  const columns=grid?3:1
  const list=useRef<HTMLDivElement>(null)
  const vm=useVirtualizer({count:Math.ceil(matches.length/columns),getScrollElement:()=>list.current,estimateSize:()=>36,overscan:5})
  const change=(values:string[],which:'add'|'remove'|'invert')=>{
    const next=new Set(selected)
    values.forEach(x=>which==='remove'||(which==='invert'&&next.has(x))?next.delete(x):next.add(x))
    set(next)
  }
  return <>
    <div className={'sd-check-tools '+(grid?'line':'')}>
      <input type="search" className="txt grow" aria-label={'搜索'+label} placeholder={'搜索'+label} value={filter}
        onChange={e=>{search(e.target.value);list.current?.scrollTo(0,0)}}/>
      <div className="line">
        <small className="grow">{filter?'匹配 '+num(matches.length)+' 项':'已选 '+num(selected.size)+' / '+num(items.length)}</small>
        <button className="bare" onClick={()=>change(matches,'add')}>{filter?'全选匹配':'全选'}</button>
        <button className="bare" onClick={()=>change(matches,'invert')}>反选</button>
        <button className="bare" onClick={()=>change(matches,'remove')}>{filter?'清空匹配':'清空'}</button>
      </div>
    </div>
    <div ref={list} className="sd-list">
      {!matches.length?<p>没有匹配的{label}</p>:<div style={{height:vm.getTotalSize(),position:'relative'}}>
        {vm.getVirtualItems().map(r=><div className="sd-options" key={r.index}
          style={{gridTemplateColumns:'repeat('+columns+',minmax(0,1fr))',transform:'translateY('+r.start+'px)'}}>
          {matches.slice(r.index*columns,(r.index+1)*columns).map(x=>
            <label title={labels?.get(x)??x} key={x}>
              <input type="checkbox" checked={selected.has(x)} onChange={()=>change([x],'invert')}/>
              <span className="clip" style={{whiteSpace:'pre'}}>{labels?.get(x)??x}</span>
            </label>)}
        </div>)}
      </div>}
    </div>
  </>
}
