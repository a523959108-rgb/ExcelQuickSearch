import {SheetEditor} from "./DeferredDialogs"
import {useEffect,useState,useRef,type ReactNode} from 'react'
import {Cpu,ScrollText,Database,FolderOpen,FolderPlus,HardDriveDownload,LockKeyhole,ShieldCheck,Settings2,RefreshCw,CheckCircle2,RotateCw,TriangleAlert,FileSpreadsheet,Search,ArrowRight,ShieldOff,KeyRound,Trash2} from 'lucide-react'
import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {Welcome,Modal} from './Chrome'
import {rereadFile,rereadHint} from './rereadFile'
import {engine,num,basename,isSplitSource,type Root} from './data'
import type {OpenSplitSource} from './SplitSource'
import {Acceleration} from './Acceleration'
import {Diagnostics} from './Diagnostics'
import './settings.css'

type Props={addSource:OpenSplitSource,library:string|null|undefined,close:()=>void,onLibrary:(path:string|null)=>void,onRefresh:()=>void}
type Options={startup:boolean,watch:boolean,minutes:number,backupDir:string|null,backupKeep:number,backupDays:number,hotkey:boolean,shortcut:string,tray:boolean,suite:string}
type Info={settings:Options,encrypted:boolean,portable:boolean,size:number,main:number,free:number,compactIndex:boolean,warning:string}
type Folder=Root&{enabled:boolean,state:string,lastScanMs:number,files:number,rows:number,error:string}
type Doc={splitSource?:boolean,id:number,workspaceId:number,file:string,path:string,state:string,rows:number,lastGoodMs:number,error:string,blocks:{sheet:string,block:string,warnings:string[]}[]}
type Health={roots:Folder[],files:Doc[],dbId:string,revision:number}
type Mode='new'|'unlock'|'rekey'|'restore'|'private'
type Opened={path:string,protected?:boolean,name:string}
type Row=[string,number,string[]]
const admin=<T,>(op:string,args:object={})=>invoke<T>("admin",{op,args})
const date=(n:number)=>n?new Date(n).toLocaleString('zh-CN',{hour12:false}):'暂无记录'
const mb=(n:number)=>(n/1048576).toLocaleString('zh-CN',{maximumFractionDigits:2})+' MiB'
const statuses:Record<string,string>={ok:'正常',offline:'离线',missing:'已删除',protected:'需密码',error:'读取失败',pending:'等待中',warn:'待复核',locked:'占用'}
const state=(d:Doc)=>{
 if(d.state==='ok'&&d.blocks.some(b=>b.warnings?.length))return 'warn'
 if(d.state==='error'||d.state==='missing'&&d.error)return /占用|独占/.test(d.error)?'locked':'error'
 return d.state
}
const nav=[['资料库',Database],['来源与表头',FolderOpen],['同步与偏好',Settings2],['诊断与日志',ScrollText],['计算与缓存',Cpu]] as const

function Secret({mode,title,busy,error,submit,close}:{mode:Mode,title:string,busy:string,error:string,submit:(key:string)=>void,close:()=>void}){
 const [key,set]=useState(''),[again,repeat]=useState(''),[secure,choose]=useState(true)
 const fresh=mode==='new'||mode==='rekey'
 const remaining=Math.max(0,8-Array.from(key).length)
 const valid=fresh?!secure||(key===again&&Array.from(key).length>=8):!!key||mode==='restore'
 return <Modal title={{new:'新建索引库',unlock:'解锁资料库',restore:'恢复到新资料库',private:'临时查阅加密表格',rekey:'更改加密方式'}[mode]} close={close}>
 <form className="password-form" onSubmit={e=>{e.preventDefault();if(valid&&!busy){submit(secure?key:'');set('');repeat('')}}}>
 {title&&<div className="line path"><KeyRound/>{title}</div>}
 {fresh&&<>
  <div className="line"><button type="button" aria-pressed={secure} onClick={()=>choose(true)}><ShieldCheck/>加密库 · 推荐</button><button type="button" aria-pressed={!secure} onClick={()=>choose(false)}><ShieldOff/>普通库</button></div>
  <p>{secure?'请妥善保管密码，遗忘后无法找回。锁屏或闲置 15 分钟后需要重新解锁。':'索引、查询记录和快照以明文保存，请确认符合本机资料存放要求。'}</p>
  {mode==='rekey'&&<p>先备份，再另建一份并切换。原库及其备份仍保留原有加密方式。</p>}
 </>}
 {mode==='restore'&&<p>选择备份后再指定新位置。普通库请留空，当前库和备份都会完整保留。</p>}
 {mode==='private'&&<p>仅在本次窗口中检索可见工作表，不加入索引、历史或图钉。需要本机 Excel 或 WPS，可读取最多 10 万个单元格。</p>}
 {fresh&&secure&&<label htmlFor="new-password">设置密码 · 至少 8 位</label>}
 {secure&&<input id="new-password" data-initial-focus aria-describedby={fresh?"key-feedback":undefined} aria-label="密码" autoFocus autoComplete="off" type="password" value={key} placeholder={fresh?'设置密码，至少 8 位':mode==='private'?'原表打开密码':mode==='restore'?'备份密码（普通库留空）':'资料库密码'} onChange={e=>set(e.target.value)}/>}
 {fresh&&secure&&<><label htmlFor="repeat-password">确认密码</label><input id="repeat-password" aria-describedby="key-feedback" aria-label="确认密码" autoComplete="off" type="password" value={again} placeholder="再次输入密码" onChange={e=>repeat(e.target.value)}/><span id="key-feedback" role="status" className={again&&again!==key?"error":"muted"}>{[remaining?"还差 "+remaining+" 位":"",again?(again!==key?"两次密码不一致":remaining?"":"两次密码一致"):"请再次输入密码"].filter(Boolean).join(" · ")}</span></>}
 {error&&<span role="alert" className="error">{error}</span>}
 <button className="primary" disabled={!!busy||!valid}>{busy||(fresh?'选择保存位置':mode==='restore'?'选择备份文件':mode==='private'?'只读打开':'解锁')}<ArrowRight/></button>
 </form></Modal>
}
function PrivateView({rows,close}:{rows:Row[],close:()=>void}){
 const [q,query]=useState(''),[max,more]=useState(120)
 const shown=rows.filter(([, ,cells])=>cells.some(s=>s.slice(s.indexOf('  ')+2).toLowerCase().includes(q.toLowerCase())))
 return <Modal title="临时只读会话" close={close} wide><div className="private-view">
  <div className="line"><Search/><input autoComplete="off" className="grow" value={q} placeholder="在加密文件内查找" onChange={e=>{query(e.target.value);more(120)}}/><small>{num(shown.length)} 行</small><button onClick={close}>关闭并清除</button></div>
  <p>仅显示非空单元格。关闭窗口或锁库时清除本次内容。</p>
  {shown.slice(0,max).map(([sheet,r,cells])=><div className="private-row" key={JSON.stringify([sheet,r])}><b>{sheet} · 第 {r} 行</b><span>{cells.join('　 |　')}</span></div>)}
  {shown.length>max&&<button onClick={()=>more(max+120)}>继续查看</button>}
 </div></Modal>
}
export function Settings({library,close,onLibrary,onRefresh,addSource}:Props){
 const [tab,pick]=useState(0),[id,folder]=useState(0),[status,filter]=useState(''),[q,query]=useState(''),[max,limit]=useState(60)
 const [busy,wait]=useState(''),[error,fail]=useState(''),[note,tip]=useState(''),[title,name]=useState('')
 const [info,set]=useState<Info>(),[health,list]=useState<Health>({roots:[],files:[],dbId:"",revision:0}),[keepHistory,keep]=useState(false)
 const [mode,modeSet]=useState<Mode>(),[source,edit]=useState<Doc>(),[doc,file]=useState(0),[rows,show]=useState<Row[]>()
 const [diagnostic,showLog]=useState(false)
 const [confirm,ask]=useState<{text:string,yes:()=>void}>()
 const once=useRef(false),session=useRef(0)
 const mounted=typeof library==='string'
 const opt=info?.settings
 function perform(label:string,job:()=>Promise<void>){
   wait(label);fail('');tip('')
   void job().catch(e=>fail(String(e))).finally(()=>wait(''))
 }
 function dialog(m:Mode,t=''){fail('');tip('');name(t);modeSet(m)}
 function choose(op:string,password=''){
   const current=session.current
   perform(op==='bootstrap'?'正在载入资料库…':'正在处理…',async()=>{
     if(op==='private'){
       const result=await admin<Row[]>(op,{id:doc,password})
       if(session.current===current){modeSet(undefined);show(result)}
       return
     }
     const out=await admin<Opened|null>(op,{password})
     if(out?.protected){dialog('unlock',out.name);return}
     if(out?.path){modeSet(undefined);onLibrary(out.path)}
   })
 }
 async function reload(){
   const [d,h,p]=await Promise.all([admin<Info>('info'),engine<Health>('workspaces'),engine<{keepHistory:boolean}>('get')])
   set(d);list(h);keep(!!p.keepHistory)
 }
 useEffect(()=>{
   if(once.current)return
   once.current=true
   if(library===undefined)choose('bootstrap')
   else if(mounted)perform('读取来源…',reload)
 },[])
 useEffect(()=>{
   const stop=listen('private-closed',()=>{session.current++;modeSet(undefined);show(undefined)})
   const done=listen('index-done',()=>{if(mounted)void reload().catch(e=>fail(String(e)))})
   return ()=>{session.current++;void stop.then(f=>f());void done.then(f=>f())}
 },[mounted])
 useEffect(()=>limit(60),[q,id,status])
 const request=(text:string,yes:()=>void)=>ask({text,yes})
 function change(data:Partial<Options>){
   perform('保存偏好…',async()=>{const settings=await admin<Options>('options',{...opt,...data});set(old=>old&&{...old,settings});tip('偏好已保存')})
 }
 function apply(job:()=>Promise<unknown>,message='已更新'){
   perform('正在处理…',async()=>{await job();await reload();onRefresh();tip(message)})
 }
 function reread(d:Doc){
   perform('正在重新读取「'+d.file+'」…',async()=>{
     const target={id:d.id,file:d.file,splitSource:isSplitSource(d)}
     tip(await rereadFile(target,health,engine,()=>{onRefresh();return reload()}))
   })
 }
 const splitSource=(path?:string)=>addSource(path,()=>perform('读取来源…',async()=>{
   await reload();tip('只读快照已保存，可在工作表树中勾选或用于左右联查。')
 }))
 const hasFolders=health.roots.some(r=>!isSplitSource(r)&&r.enabled)
 const check=(key:'startup'|'watch'|'hotkey'|'tray',label:string)=><label><input type="checkbox" checked={!!opt?.[key]} onChange={e=>change({[key]:e.target.checked})}/>{label}</label>
 const visible=health.files.filter(d=>(!id||d.workspaceId===id)&&(!status||state(d)===status)&&d.path.toLowerCase().includes(q.toLowerCase()))
 const line=(label:string,children:ReactNode)=><div className="pref-line"><b>{label}</b><div>{children}</div></div>
 const panes=info&&opt&&[
  <div className="db-actions">
    <div className="line"><Database/><strong className="grow clip" title={library||''}>{basename(library||'')}</strong><span className="badge">{info.encrypted?'已加密':'普通库'}</span><small>{info.portable?'便携版 · ':''}{mb(info.size)}</small></div>
    <div className="path">{library}</div>
    <div className="line"><button onClick={()=>dialog('new')}>新建索引库</button><button onClick={()=>choose('open')}>打开已有库</button><button onClick={()=>perform('锁库…',async()=>{await admin('lock');onLibrary(null)})}><LockKeyhole/>立即锁库</button></div>
    {line('备份与恢复',<>
       <div className="line"><button onClick={()=>perform('正在备份并校验…',async()=>{const p=await admin<string|null>('backup');if(p)tip('已验证备份 · '+p)})}><HardDriveDownload/>立即备份</button><button onClick={()=>dialog('restore')}>恢复备份</button></div>
       <div className="line">自动备份<select aria-label="自动备份周期" value={opt.backupDays} onChange={e=>change({backupDays:+e.target.value})}>{[0,1,3,7,30].map(n=><option key={n} value={n}>{n===0?'关闭':n===1?'每天':'每 '+n+' 天'}</option>)}</select>
       保留<select aria-label="保留份数" value={opt.backupKeep} onChange={e=>change({backupKeep:+e.target.value})}>{[3,7,14,30,60].map(n=><option key={n}>{n}</option>)}</select>份</div>
       <div className="line"><span className="clip grow" title={opt.backupDir||''}>{opt.backupDir||'库所在目录的 EQS-Backups'}</span>
        <button onClick={()=>apply(()=>admin('backupDir'))}>更改目录</button>{opt.backupDir&&<button onClick={()=>apply(()=>admin('backupDir',{reset:true}))}>恢复默认</button>}</div>
       <p>首次变更后自动备份。每份备份沿用当时的加密方式。</p></>)}
    {line('库维护',<>
       <div className="line"><button onClick={()=>request('迁移前先备份，校验新库后切换。旧库由你确认后自行清理。',()=>choose('migrate'))}>迁移到新位置</button><button onClick={()=>dialog('rekey')}>改密或切换加密</button>
       <button onClick={()=>request('将优化检索索引并回收空闲空间，无需重导。请先备份，预留至少 '+mb(info.size*1.5)+' 可用空间。整理大库可能需要几分钟，请等到完成再退出。',()=>perform('正在整理索引和回收空间…',async()=>{const n=await admin<number>('compact');await reload();tip('整理完成 · 已回收 '+mb(n))}))}>整理空间</button></div>
       {info.main!==undefined&&<p><b>{info.compactIndex?'精简索引':'旧版索引 · 整理空间可升级'}</b><br/>主库 {mb(info.main)}，写入日志 WAL {mb(Math.max(0,info.size-info.main))}，库内可复用 {mb(info.free)}。备份另计。</p>}
       <p>迁移和改密请选择新的文件名。剪贴板、源表和导出文件不受索引库密码保护。</p></>)}
  </div>,
  <div className="health">
   <div className="line"><button className="primary" onClick={()=>apply(()=>invoke('scan',{add:true}),'来源已刷新')}><FolderPlus/>添加文件夹</button>
    <button onClick={()=>splitSource()}><Database/>添加拆分库（只读）</button>
    <button disabled={!hasFolders} onClick={()=>apply(()=>invoke('scan',{add:false}))}><RefreshCw/>增量同步</button>
    <button disabled={!hasFolders} onClick={()=>request('将重新解析启用的文件夹，保留拆分库快照、图钉、收集和已保存的规则。',()=>apply(()=>engine('rebuild')))}>强制重建</button>
    <button onClick={()=>perform('正在转换…',async()=>{const p=await admin<{path:string,source:string}|null>('convert');if(p)tip('源文件 '+p.source+' 已另存为 '+p.path)})}>用 WPS 转换 .et</button>
   </div>
   {health.roots.some(isSplitSource)&&<p>拆分库只保留手动刷新时的快照。文件夹同步和强制重建不会刷新快照。</p>}
   {health.roots.map(r=>{
    const split=isSplitSource(r)
    const message=split?'移除 '+r.path+' 的 '+num(r.rows)+' 行查询快照？拆分库、图钉和收集记录都会保留。'
      :'移除 '+r.path+' 的 '+r.files+' 个文件、'+num(r.rows)+' 行索引？原表、图钉和收集快照都会保留。'
    return <div key={r.id} className="root-row"><div className="grow">
     <div className="clip" title={r.path}><b>{split?'拆分库（只读） · '+basename(r.path):r.path}</b></div>
     {split&&<div className="clip" title={r.path}>{r.path}</div>}
     <small>{r.enabled?(r.state==='online'?'启用':'离线或异常'):'已停用'} · {!split&&r.files+' 个文件 · '}{num(r.rows)} 行 · {split&&'快照 '}{date(r.lastScanMs)}</small>
     {r.error&&<div className="warn">{r.error}</div>}</div>
     <button onClick={()=>apply(async()=>{await engine('toggle',{id:r.id,enabled:!r.enabled});if(!split&&!r.enabled)await invoke('scan',{add:false})})}>{r.enabled?'停用':'启用'}</button>
     {split?<button disabled={!r.enabled} onClick={()=>splitSource(r.path)}>刷新快照</button>:<button onClick={()=>apply(()=>engine('relocate',{id:r.id}))}>重定位</button>}
     <button className="icon" title="移除来源" onClick={()=>request(message,()=>apply(async()=>{await invoke('remove_root',{id:r.id});folder(0)}))}><Trash2/></button></div>
   })}
   <div className="line filters">
    <select aria-label="文件夹" value={id} onChange={e=>folder(+e.target.value)}><option value={0}>全部来源</option>{health.roots.map(r=><option key={r.id} value={r.id}>{isSplitSource(r)&&"只读 · "}{basename(r.path)}</option>)}</select>
    <select aria-label="文件状态" value={status} onChange={e=>filter(e.target.value)}><option value="">全部状态</option>{Object.keys(statuses).map(k=><option key={k} value={k}>{statuses[k]} · {health.files.filter(d=>state(d)===k).length}</option>)}</select>
    <input className="grow" value={q} placeholder="查找文件或路径" onChange={e=>query(e.target.value)}/><small>{visible.length} 个</small>
   </div>
   {!visible.length&&<p>{health.roots.length?'未找到符合条件的文件。':'可添加存放 Excel 或 CSV 的文件夹，也可单独加入拆分库的只读快照。'}</p>}
   {visible.slice(0,max).map(d=><div className="file-row" key={d.id}>
     <div className="line"><FileSpreadsheet/><b className="clip grow" title={d.path}>{d.file}</b><span className={state(d)==='ok'?'accent':'warn'}>{statuses[state(d)]||d.state}</span>
     {isSplitSource(d)?<small>只读快照</small>:<><button title={d.path+"\n"+rereadHint} aria-label={"重新读取 "+d.path}
       disabled={!health.roots.some(r=>r.id===d.workspaceId&&r.enabled)} onClick={()=>reread(d)}><RotateCw/>重新读取</button>
     {d.state==='protected'?<button disabled={!/\.xlsx$/i.test(d.file)} onClick={()=>{file(d.id);dialog('private',d.file)}}>临时查阅</button>:<button disabled={state(d)==='missing'} onClick={()=>edit(d)}>修正表头</button>}</>}</div>
     <small>{d.blocks.length} 个表块 · {d.rows>0&&d.state!=='ok'&&(d.state==='missing'?'历史记录 ':'旧版 ')}{num(d.rows)} 行 · 上次成功读取 {date(d.lastGoodMs)}</small>
     {d.error&&<div className="warn">{d.error}</div>}
     {d.blocks.map(b=>b.warnings?.length?<div key={b.sheet+b.block} className="warn">{b.sheet} / {b.block} · {b.warnings.join('，')}</div>:null)}
    </div>)}
    {visible.length>max&&<button onClick={()=>limit(max+60)}>继续查看</button>}
  </div>,
  <div>
    {line('文件夹同步',<>{check('startup','启动后后台比对来源')}{check('watch','实时监听文件变动，合并两秒内的保存事件')}
      <label>定期比对<select disabled={!opt.watch} value={opt.minutes} onChange={e=>change({minutes:+e.target.value})}>{[1,5,10,30,60].map(x=><option key={x} value={x}>每 {x} 分钟</option>)}</select></label>
      <label><input type="checkbox" checked={keepHistory} onChange={e=>{const value=e.target.checked;apply(()=>engine('set',{keepHistory:value}))}}/>保留已删除来源的历史索引</label></>)}
    {line('打开原表',<><select aria-label="办公套件" value={opt.suite} onChange={e=>change({suite:e.target.value})}>
      <option value="auto">复用已打开的表格，优先 Excel</option><option value="excel">Microsoft Excel</option><option value="wps">WPS 表格</option><option value="system">跟随系统</option></select>
      <p>双击结果定位到表块首格。CSV 使用系统关联程序，宏安全无法确认时请手动打开。</p></>)}
    {line('系统偏好',<>{check('tray','关闭窗口时最小化到托盘')}{check('hotkey','全局快捷键呼出或隐藏工作台')}<select aria-label="全局快捷键" value={opt.shortcut||"Alt+Space"} onChange={e=>change({shortcut:e.target.value})}>{["Alt+Space","Ctrl+Shift+Space","Ctrl+Alt+F","Ctrl+Alt+Q"].map(k=><option key={k}>{k}</option>)}</select><p>注册快捷键失败时，请检查是否已被其他程序占用。</p></>)}
    {line('诊断',<><span>不记录检索正文、行值和密码。</span><button onClick={()=>apply(()=>admin('clear'),'运行提示已清除')}>清除运行提示</button></>)}
  </div>
 ]
 return <>
 {!mounted?<><Welcome busy={busy} error={mode?'':error} choose={existing=>existing?choose('open'):dialog('new')}/>
  <div className="start-actions"><button onClick={()=>showLog(true)}>诊断与日志</button>{library===null&&<button onClick={()=>choose('resume')} disabled={!!busy}>重新打开上次的库</button>}<button onClick={()=>dialog('restore')} disabled={!!busy}>从备份恢复</button></div></>:
 <Modal title="资料库设置" close={close} wide>
  <div className="pref-layout">
   <nav>{nav.map(([label,Icon],i)=><button key={i} aria-pressed={tab===i} onClick={()=>pick(i)}><Icon/>{label}</button>)}</nav>
   <div className="pref-content">
    {!!busy&&<div role="status" className="line pref-alert"><RefreshCw className="spin"/>{busy}<button onClick={()=>void admin('cancel')}>取消查询或扫描</button></div>}
    {error&&<div className="pref-alert line error" role="alert"><TriangleAlert/>{error}</div>}
    {info?.warning&&<div className="pref-alert warn">{info.warning}</div>}
    {note&&<div className="pref-alert line accent"><CheckCircle2/>{note}</div>}
    <fieldset disabled={!!busy&&tab!==3}>{tab===3?<Diagnostics/>:tab===4&&info?<Acceleration encrypted={info.encrypted}/>:panes?.[tab]}</fieldset>
   </div>
  </div>
 </Modal>}
 {diagnostic&&<Modal title="诊断与日志" wide close={()=>showLog(false)}><Diagnostics/></Modal>}
 {mode&&<Secret mode={mode} title={title} busy={busy} error={error} submit={key=>choose(mode,key)} close={()=>{modeSet(undefined);fail('')}}/>}
 {source&&<SheetEditor path={source.path} sheet={source.blocks[0]?.sheet||''} close={()=>edit(undefined)} onRefresh={()=>{perform('重新读取规则…',reload);onRefresh()}}/>}
 {rows&&<PrivateView rows={rows} close={()=>show(undefined)}/>}
 {confirm&&<Modal title="确认操作" close={()=>ask(undefined)}><p>{confirm.text}</p><div className="buttons"><button onClick={()=>ask(undefined)}>取消</button><button className="primary" onClick={()=>{ask(undefined);confirm.yes()}}>继续</button></div></Modal>}
 </>
}
