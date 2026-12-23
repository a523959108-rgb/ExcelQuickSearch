import {useEffect, useRef, useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Copy,Download,RefreshCw,Trash2} from 'lucide-react'
import {copyText} from './data'

const admin=<T,>(op:string)=>invoke<T>('admin',{op})

export function Diagnostics(){
 const [log,show]=useState(''),[busy,wait]=useState(false),[note,notify]=useState(''),[clear,confirm]=useState(false)
 const preview=useRef<HTMLPreElement>(null)
 function run(job:()=>Promise<void>){
  notify(''); wait(true);confirm(false)
  void job().catch(e=>notify(String(e))).finally(()=>wait(false))
 }
 async function refresh(remove=false){
  const text=await admin<string>(remove?'clear_log':'diagnostics')
  const [head,...lines]=text.trimEnd().split(/\r?\n/)
  show([head,...lines.slice(-150)].join('\r\n'))
  if(remove)notify('本机历史日志已清空')
 }
 useEffect(()=>run(refresh),[])
 useEffect(()=>{if(preview.current)preview.current.scrollTop=preview.current.scrollHeight},[log])
 return <div className="diag">
  <div className="line"><b className="grow">最近 150 条记录</b>
   <button disabled={busy} onClick={()=>run(refresh)}><RefreshCw/>刷新</button>
   <button disabled={busy||!log} onClick={()=>run(async()=>{await copyText(log);notify('已复制当前预览')})}><Copy/>复制最近记录</button>
   <button className="primary" disabled={busy||!log} onClick={()=>run(async()=>{if(await admin('export_log'))notify('已导出全部日志')})}><Download/>导出全部日志</button>
  </div>
  <p>遇到卡顿时，记下大致时间和最后点击的操作。重启后也可以复制这里的记录，或把导出的 TXT 发给排查人员。</p>
  <pre tabIndex={0} aria-label="诊断日志" ref={preview}>{log||'暂无记录'}</pre>
  <p>BEGIN 是开始，OK 是完成，ERROR 是失败。ms 为耗时，hostMiB 和 peakMiB 是主进程当前和峰值内存，不含界面子进程。UI_FRAME 包含排队和界面等待时间。</p>
  <p>日志仅保存在本机，最多两份，每份 512 KiB。不记录文件名、路径、单元格内容、搜索词或密码。发送前请检查内容。</p>
  <div className="line"><span role="status" className="grow">{note}</span>
   {clear?<><b>清除本机日志？</b><button onClick={()=>confirm(false)}>取消</button><button disabled={busy} onClick={()=>run(()=>refresh(true))}>确认清空</button></>:
    <button disabled={busy} onClick={()=>confirm(true)}><Trash2/>清空日志</button>}
  </div>
 </div>
}
