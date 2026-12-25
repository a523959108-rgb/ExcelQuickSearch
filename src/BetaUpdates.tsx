import {useCallback,useEffect,useRef,useState} from 'react'
import {createPortal} from 'react-dom'
import {invoke} from '@tauri-apps/api/core'
import {ArrowUpCircle,CheckCircle2,Download,LoaderCircle,RefreshCw,X} from 'lucide-react'
import {version as installed} from '../package.json'
import {useEvent} from './useDesk'
import './BetaUpdates.css'

type Release={current:string;version:string;portable:boolean;notes:string;bytes:number;available:boolean;path?:string}
type Progress={done:number;total:number}
const autoKey='eqs.beta.autoCheck'
const size=(n:number)=>(n/1048576).toFixed(1)+' MB'
const request=(action:'check'|'apply',version='')=>invoke<Release>('beta_update',{action,version})

export function BetaUpdates({working}:{working:boolean}){
 const [auto,enable]=useState(()=>localStorage.getItem(autoKey)!=='off')
 const [open,show]=useState(false),[later,defer]=useState(false)
 const [release,set]=useState<Release>(),[error,fail]=useState('')
 const [phase,stage]=useState<'idle'|'checking'|'applying'|'saved'|'installing'>('idle')
 const [progress,report]=useState<Progress>()
 const locked=useRef(false),dialog=useRef<HTMLDialogElement>(null),startup=useRef<number>()
 const checking=phase==='checking',applying=phase==='applying',saved=phase==='saved',installing=phase==='installing'
 const pending=applying||installing,available=release?.available&&!saved&&!installing
 const ready=available&&!later
 useEvent<Progress>('beta-update-progress',p=>{if(applying)report(p)})

 const check=useCallback(async()=>{
  if(locked.current)return
  clearTimeout(startup.current)
  locked.current=true
  stage('checking');fail('')
  try{
   const result=await request('check')
   set(result);defer(false)
  }catch(e){
   // A failed background check never interrupts a desk or replaces the last release.
   fail('无法检查更新。请确认可访问 GitHub 后重试。'+String(e))
  }finally{locked.current=false;stage('idle')}
 },[])
 useEffect(()=>{
  if(!auto)return
  startup.current=window.setTimeout(check,3000)
  const daily=window.setInterval(check,24*60*60*1000)
  return ()=>{clearTimeout(startup.current);clearInterval(daily)}
 },[auto,check])
 useEffect(()=>{
  if(!open)return
  const modal=dialog.current!
  modal.showModal()
  return ()=>modal.close()
 },[open])

 function close(){
  if(pending)return
  if(available)defer(true)
  show(false)
 }
 async function apply(){
  if(!release||!available||working||locked.current)return
  locked.current=true
  stage('applying');fail('');report(undefined)
  try{
   const result=await request('apply',release.version)
   set(result)
   stage(result.portable?'saved':'installing')
  }catch(e){
   fail('更新未完成。'+String(e))
   stage('idle')
  }finally{locked.current=false}
 }
 const total=progress?.total||release?.bytes||0,done=progress?.done||0
 const title=available?'发现新版本 '+release.version:'Beta 更新'
 return <>
  <button className={'beta-entry'+(ready?' beta-new':'')} title={title+' · 查看版本与自动检查设置'}
   aria-haspopup="dialog" onClick={()=>show(true)}>
   <ArrowUpCircle/><span aria-live="polite">{ready?'有更新':'Beta 更新'}</span>
  </button>
  {open&&createPortal(<dialog aria-label="Beta 更新" className="beta-dialog" ref={dialog}
   onCancel={e=>{e.preventDefault();close()}} onClick={e=>{if(e.target===e.currentTarget)close()}}>
   <section>
    <header className="line">
     <h2 className="grow">Beta 更新</h2>
     <button className="icon" disabled={pending} aria-label="关闭" onClick={close}><X/></button>
    </header>
    <div className="beta-state line" role="status">
     {pending||checking?<LoaderCircle className="spin"/>:available||!release?<ArrowUpCircle/>:<CheckCircle2/>}
     <div>
      <strong>{checking?'正在检查更新…':applying?'正在下载并校验…':installing?'正在安装并重启…':saved?'便携版已下载并校验':available?title:release?'已是最新版本':'查看 GitHub 上的最新版本'}</strong>
      <div>当前版本 {release?.current||installed}{release&&(release.portable?' · 便携版':' · 安装版')}
       {available&&release.bytes>0&&' · '+size(release.bytes)}</div>
     </div>
    </div>
    {error&&<p className="error" role="alert">{error}</p>}
    {applying&&<div className="beta-progress" role="status">
     <progress aria-label="下载进度" max={total||1} value={total&&progress?Math.min(done,total):undefined}/>
     {progress?size(done)+(total?' / '+size(total):''):'正在连接 GitHub…'}
    </div>}
    {saved?<><p>已打开保存位置。请退出软件，将新版解压到新文件夹，再打开原资料库。</p>
     {release?.path&&<div className="path">{release.path}</div>}</>:!pending&&available&&<>
      {release.notes&&<div className="beta-notes" tabIndex={0} aria-label="版本说明">{release.notes}</div>}
      <p className="warn">{working?'工作台有任务运行中，请等待完成后再更新。':release.portable?
       '下载校验后会打开保存位置。请保存工作并退出软件，再手动解压更新。':
       '更新将自动下载、校验并重启软件。请先保存两个工作台中的工作。'}</p>
    </>}
    {!pending&&<>
     <div className="beta-policy">
      <label><input type="checkbox" checked={auto} onChange={e=>{
       localStorage.setItem(autoKey,e.target.checked?'on':'off')
       enable(e.target.checked)
      }}/>启动时及每 24 小时自动检查更新</label>
      <p>检查和下载会连接 GitHub，不上传表格、资料库或搜索内容。离线可正常使用两个工作台，更新前会征求确认。</p>
     </div>
     <div className="buttons">
      <button disabled={checking} className={available?'bare':'primary'} onClick={check}><RefreshCw/>{error?'重新检查':'检查更新'}</button>
      <div className="grow"/>
      <button onClick={close}>{available?'稍后':'关闭窗口'}</button>
      {available&&<button className="primary" disabled={working||checking} onClick={apply}><Download/>{release.portable?'下载便携版':'更新并重启'}</button>}
     </div>
    </>}
   </section>
  </dialog>,document.body)}
 </>
}
