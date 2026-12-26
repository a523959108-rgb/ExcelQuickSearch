import {useState} from 'react'
import {AlertTriangle} from 'lucide-react'
import {basename, num} from './data'
import type {ImportPreview} from './splitApi'

type Props={
  db:string, files:string[], preview:ImportPreview,
  back:()=>void, cancel:()=>void, submit:()=>void
}

export function SplitImportReview({db,files,preview,back,cancel,submit}:Props) {
  const [accepted,accept]=useState(false)
  const {rows,sheets,days,dayCount,overlapDays,replacedRows,shrinkingDays,undated,undatedReplaced}=preview
  const replaces=overlapDays>0||undatedReplaced>0
  return <div className="sd-import-review">
    <div className="sd-import-target"><strong>目标拆分库</strong>　{db}</div>
    <div className="line sd-import-heading">
      <strong>{num(files.length)} 份工作簿 · {num(rows)} 行</strong>
      <small>仅读取每份文件的首张工作表</small>
    </div>
    <div className="sd-sample previewtable sd-import-sheets">
      <table aria-label="各工作簿首张工作表">
        <thead><tr><th>文件</th><th>首张工作表</th><th>表头行</th><th>列数</th><th>明细行</th><th>无有效日期</th></tr></thead>
        <tbody>{sheets.map((s,i)=><tr key={files[i]}>
          <td title={files[i]}>{basename(files[i])}</td>
          <td title={s.sheet}>{s.sheet}{s.sheetCount>1&&<span className="warn">（共 {num(s.sheetCount)} 张）</span>}</td>
          <td>{num(s.headerRow)}</td><td>{num(s.columns)}</td><td>{num(s.rows)}</td>
          <td className={s.undated?'warn':''}>{num(s.undated)}{!s.hasDateFields&&' · 缺日期列'}</td>
        </tr>)}</tbody>
      </table>
    </div>
    {rows>0?<div className="sd-import-heading">
      <strong>{num(dayCount)} 个业务日 · 新增 {num(dayCount-overlapDays)} 天</strong>
      {overlapDays>0&&<strong className="warn"> · 整日替换 {num(overlapDays)} 天的 {num(replacedRows)} 行旧明细</strong>}
      {shrinkingDays>0&&<strong className="warn"> · 其中 {num(shrinkingDays)} 天行数减少</strong>}
    </div>:<p className="warn">首张工作表中没有可导入的明细，请返回检查文件和表头。</p>}
    {!!days.length&&<div className="sd-sample previewtable sd-import-days">
      <table aria-label="业务日期替换明细">
        <thead><tr><th>业务日期</th><th>原有行数</th><th>本批行数</th><th>行数变化</th><th>处理方式</th></tr></thead>
        <tbody>{days.map(({date,oldRows,newRows})=><tr key={date}>
          <td>{date}</td><td>{num(oldRows)}</td><td>{num(newRows)}</td>
          <td className={newRows<oldRows?'warn':''}>{newRows>oldRows?'+':''}{num(newRows-oldRows)}</td>
          <td className={oldRows?'warn':'accent'}>{oldRows?'整日替换':'新增'}</td>
        </tr>)}</tbody>
      </table>
    </div>}
    {days.length<dayCount&&<p>仅列出前 {num(days.length)} 天，优先显示行数减少和整日替换的日期。汇总包含全部日期。</p>}
    {(undated>0||undatedReplaced>0)&&<p>本批无有效日期 {num(undated)} 行。仅替换相同文件的 {num(undatedReplaced)} 行无日期旧明细，其他无日期明细保留。</p>}
    {overlapDays>0&&<div className="line warn sd-import-warning">
      <AlertTriangle/>同日未再次提供的客户明细也会删除。若当天数据分在多份文件中，请返回一次选齐。
    </div>}
    <div className="buttons">
      {replaces&&<label className="grow">
        <input type="checkbox" checked={accepted} onChange={e=>accept(e.target.checked)}/>
        {overlapDays?'我已选齐同日文件，确认整日替换':'确认替换相同文件的无日期旧明细'}
      </label>}
      <button data-initial-focus onClick={cancel}>取消导入</button>
      <button onClick={back}>返回调整</button>
      <button className={replaces?'danger':'primary'} disabled={!rows||(replaces&&!accepted)} onClick={submit}>
        {replaces?'确认覆盖并导入':'确认导入 '+num(rows)+' 行'}
      </button>
    </div>
  </div>
}
