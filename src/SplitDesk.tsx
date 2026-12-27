import {useEffect, useMemo, useRef, useState} from 'react'
import {
  ArchiveRestore, CalendarDays, CheckCircle2, Columns3, Database, DatabaseZap, FileInput,
  FileSpreadsheet, FolderOpen, History, LoaderCircle, Settings2, UsersRound, X
} from 'lucide-react'
import {inQueryFolder} from './outputLocation'
import {Modal} from './Chrome'
import {basename, copyText, num} from './data'
import {version} from '../package.json'
import {
  split, cancelSplit, watchSplit, splitPick, saveCompactCopy, sameSplitScope,
  type CompactCopy, type ImportPreview, type Info, type Plan, type Preview, type SplitResult
} from './splitApi'
import {SplitCalendar, SplitChecks, periodText, type Period} from './SplitControls'
import {
  fieldLabels, restoreFields, restoreNames, saveFields, saveNames, similarCustomers,
  type FieldScope, type Lists, type NameScope
} from './splitScope'
import {SplitImportReview} from './SplitImportReview'
import './SplitDesk.css'

type Rules = {customerConfig:string, regionConfig:string}
type Defaults = Rules & {db:string, output:string, exists:boolean}
type Delivery = SplitResult & {when:string, output:string}
type Panel = 'import'|'migrate'|'settings'|'copy'|'calendar'|'log'|'preview'|''
const empty:Info = {rows:0, fields:[], fieldKeys:[], dates:[], batches:0, bytes:0}
const blank:Rules = {customerConfig:'',regionConfig:''}
const allDays:Period = ['','']
const keys = (db:string)=>'split.settings.'+db
const time=()=>new Date().toLocaleTimeString('zh-CN')
function TaskElapsed() {
  const [seconds,setSeconds]=useState(0)
  useEffect(()=>{
    const start=performance.now()
    const timer=window.setInterval(()=>setSeconds(Math.floor((performance.now()-start)/1000)),1000)
    return ()=>window.clearInterval(timer)
  },[])
  const clock=[Math.floor(seconds/60),seconds%60].map(x=>String(x).padStart(2,'0')).join(':')
  return <span className="sd-elapsed" aria-hidden="true" title="本次操作已用时间"> {clock}</span>
}

const readSettings = (db:string)=>{
  try {return JSON.parse(localStorage.getItem(keys(db))||'{}')||{}}
  catch {return {}}
}

// This component owns the entire split session. Pending imports exist only in
// memory, never in persisted settings, and only originate from the split picker.
export function SplitDesk({folders}:{folders:string[]}) {
  const [defaults,init]=useState<Defaults>()
  const [db,selectDb]=useState('')
  const [info,update]=useState<Info>(empty)
  const [rules,changeRules]=useState<Rules>(blank)
  const [lists,setLists]=useState<Lists>()
  const [configRejected,rejectConfig]=useState(false)
  const [files,setFiles]=useState<string[]>([])
  const [importPreview,setImportPreview]=useState<ImportPreview>()
  const [legacy,setLegacy]=useState('')
  const [output,destination]=useState('')
  const [separate,setSeparate]=useState(true)
  const [period,setPeriod]=useState<Period>(allDays)
  const [customer,setCustomer]=useState('')
  const [region,setRegion]=useState('')
  const [fields,checkFields]=useState<Set<string>>(new Set())
  const [changes,setChanges]=useState<{renamed:string[],added:string[]}>({renamed:[],added:[]})
  const [confirmed,confirmFields]=useState(false)
  const [names,checkNames]=useState<Set<string>>(new Set())
  const [panel,show]=useState<Panel>('')
  const [draft,setDraft]=useState<{plan:Plan,preview:Preview}>()
  const [history,setHistory]=useState<Delivery[]>([])
  const [result,setResult]=useState<Delivery>()
  const [error,fail]=useState('')
  const [copyStatus,setCopyStatus]=useState('')
  const [compact,setCompact]=useState<CompactCopy>()
  const [logs,setLogs]=useState<string[]>([])
  const [busy,working]=useState('')
  const [stopping,stop]=useState(false)
  const lock=useRef(false)
  const task=useRef('')
  const stopRequested=useRef('')
  useEffect(()=>{
    window.dispatchEvent(new CustomEvent('split-busy',{detail:busy}))
  },[busy])
  const log=(line:string)=>{
    const entry=time()+'  '+line
    setLogs(prev=>[entry,...prev.slice(0,199)])
  }
  const report=(e:unknown)=>{
    const msg=String(e)
    setCopyStatus('')
    fail(msg);log(msg)
  }
  const copyProblem=async()=>{
    try {
      await copyText('ExcelQuickSearch '+version+' · 数据拆分\n'+error)
      setCopyStatus('已复制')
    } catch {
      setCopyStatus('复制失败，请选中文字复制')
    }
  }
  async function run(action:string,work:(taskId:string)=>Promise<void>) {
    if(lock.current)return
    const id=crypto.getRandomValues(new Uint32Array(4)).join('-')
    task.current=id
    lock.current=true
    working(action);fail('');stop(false)
    try{await work(id)}
    catch(e){report(e)}
    finally{task.current='';lock.current=false;working('');stop(false)}
  }
  const cancel=()=>{
    const id=task.current
    if(!id)return
    stopRequested.current=id
    stop(true)
    cancelSplit(id).catch(e=>{
      if(task.current===id){stopRequested.current='';report(e);stop(false)}
    })
  }
  function populate(result:Info, keep=false, saved?:FieldScope) {
    const next=restoreFields(result,keep?saveFields(info,fields,customer,region):saved)
    update(result)
    setCustomer(next.customer);setRegion(next.region);checkFields(next.selected)
    setChanges({renamed:next.renamed,added:next.added})
    if(!keep||!period.every(day=>result.dates.includes(day)))setPeriod(allDays)
    if(result.message)log(result.message)
  }
  async function loadRules(values:Rules, previous?:NameScope) {
    // A broken customer configuration must never silently expand the scope.
    rejectConfig(true)
    const data=await split<Lists>('config',values)
    const selected=restoreNames(data,previous)
    changeRules(values)
    setLists(data)
    checkNames(selected)
    rejectConfig(false)
    log(data.customers.length?'已加载 '+num(data.customers.length)+' 位客户，已选 '+num(selected.size)+' 位'+
      (selected.size?'':'。请核对名单并勾选客户。'):'客户名单为空，范围为全部客户')
  }
  const currentNames=()=>lists?saveNames(lists,names):readSettings(db).nameScope
  function activate(path:string,deliveries:Delivery[]) {
    setFiles([]);setImportPreview(undefined);setLegacy('');setDraft(undefined);setResult(undefined)
    setHistory(deliveries);setSeparate(true);selectDb(path)
    try {localStorage.setItem('split.db',path)}
    catch {fail('本次切换已生效，但无法保存拆分库路径。重启后请重新打开。')}
    window.dispatchEvent(new Event('split-db-changed'))
  }
  async function mount(path:string,create:boolean,base:Defaults) {
    const data=await split<Info>(create?'create':'info',{db:path})
    const pref=create?{}:readSettings(path)
    activate(path,Array.isArray(pref.history)?pref.history:[])
    setLists(undefined);checkNames(new Set())
    destination(pref.output||base.output)
    populate(data,false,pref.fieldScope)
    log((create?'已新建拆分库 ':'已打开拆分库 ')+path)
    const cfg={customerConfig:pref.customerConfig||base.customerConfig,regionConfig:pref.regionConfig||base.regionConfig}
    changeRules(cfg)
    await loadRules(cfg,pref.nameScope)
  }
  useEffect(()=>{
    const unsubscribe=watchSplit(log).catch(e=>{report(e);return ()=>{}})
    void run('读取拆分库',async()=>{
      const base=await split<Defaults>('defaults')
      init(base)
      const saved=localStorage.getItem('split.db')
      await mount(saved||base.db,!saved&&!base.exists,base)
    })
    return ()=>{void unsubscribe.then(dispose=>dispose())}
  },[])
  function remember(path:string,deliveries:Delivery[]) {
    if(!path||!defaults||!lists)return
    try {
      localStorage.setItem(keys(path),JSON.stringify({
        output,history:deliveries,
        fieldScope:saveFields(info,fields,customer,region),nameScope:saveNames(lists,names),
        customerConfig:rules.customerConfig===defaults.customerConfig?'':rules.customerConfig,
        regionConfig:rules.regionConfig===defaults.regionConfig?'':rules.regionConfig,
      }))
    } catch {fail('本次设置无法保存。请确认本机存储空间充足。')}
  }
  useEffect(()=>remember(db,history),[db,defaults,output,history,rules,lists,names,info,fields,customer,region])
  function offerCopy() {
    if(lock.current||!db)return
    setCompact(undefined);fail('');show('copy')
  }
  function makeCopy() {
    void run('选择副本位置',async id=>{
      const saved=await saveCompactCopy(db,()=>{
        working('另存低内存副本')
        log('准备只读复制当前拆分库')
      },id)
      if(!saved)return
      setCompact(saved)
      // A new file may reuse a former library's path. Never reuse its delivery history.
      remember(saved.path,[])
      log('低内存副本已校验，仍在使用原库。副本位置 '+saved.path)
    })
  }
  function switchToCopy() {
    if(!compact)return
    void run('打开副本',async()=>{
      const next=await split<Info>('info',{db:compact.path})
      activate(compact.path,[])
      // Keep this session's customers, columns, dates and rules. Never expand to
      // all customers just because the new file has no saved configuration.
      update(next)
      if(!sameSplitScope(info,compact.info)||!sameSplitScope(compact.info,next)) {
        checkFields(new Set());setCustomer('');setRegion('');setPeriod(allDays)
        report('副本与原库的记录数、字段或日期有变化。请重新选择客户字段、分区、日期和输出列。')
      }
      log('已打开低内存副本。请核对客户范围和配置，导入前重新选择 Excel。')
      close()
    })
  }
  function chooseDb(create:boolean) {
    void run(create?'新建库':'打开库',async()=>{
      const [path]=await splitPick(create?'new':'open')
      if(!path)return
      const base=defaults||await split<Defaults>('defaults')
      init(base)
      await mount(path,create,base)
    })
  }
  function pickFiles() {
    void run('选择文件',async()=>{
      const paths=await splitPick('files')
      if(paths.length){setFiles(paths);setImportPreview(undefined)}
    })
  }
  function checkImport() {
    if(!db||!files.length||lock.current)return
    void run('预检导入',async id=>{
      const preview=await split<ImportPreview>('import_preview',{db,files},id)
      setImportPreview(preview)
      log('预检完成，涉及 '+num(preview.dayCount)+' 个业务日，尚未写入拆分库。')
    })
  }
  function cancelImport() {
    if(lock.current)return
    setFiles([]);setImportPreview(undefined);close()
  }
  function importFiles(migrate:boolean) {
    if(lock.current||!db||!(migrate?legacy:files.length&&importPreview?.rows))return
    show('');setResult(undefined);setImportPreview(undefined)
    void run(migrate?'迁移':'导入',async id=>{
      log(migrate?'正在迁移旧拆分库':'正在导入 '+files.length+' 份原始工作簿')
      const data=migrate?await split<Info>('migrate',{db,path:legacy},id):
        await split<Info>('import_checked',{db,files,stamp:importPreview?.stamp},id)
      setFiles([]);setLegacy('');populate(data,true)
      window.dispatchEvent(new CustomEvent('split-db-changed',{detail:db}))
      const late=data.lateCancel||stopRequested.current===id
      log((migrate?'迁移':'导入')+(late?'已提交，停止请求到达较晚，数据已写入。':'完成，')+'库内共 '+num(data.rows)+' 行。快速查询中的快照需单独手动刷新。')
    })
  }
  function pickConfig(key:keyof Rules,reset=false) {
    void run('加载配置',async()=>{
      const path=reset?defaults?.[key]:(await splitPick('json'))[0]
      const keep=key==='regionConfig'||(!reset&&path===rules.customerConfig)
      if(path)await loadRules({...rules,[key]:path},keep?currentNames():undefined)
    })
  }
  function chooseOutput() {
    void run('选择目录',async()=>{
      const [path]=await splitPick('directory')
      if(path)destination(path)
    })
  }
  function openDir(path:string) {
    void split('folder',{path}).catch(report)
  }
  const overlapsQuery=inQueryFolder(output,folders)
  const labels=useMemo(()=>fieldLabels(info),[info])
  const fieldName=(key:string)=>labels.get(key)||''
  const customers=lists?.customers||[]
  const similar=useMemo(()=>similarCustomers(customers),[customers])
  const missingRegion=!!region&&!labels.has(region)
  const chosen=useMemo(()=>customers.filter(x=>names.has(x)),[customers,names])
  const conflicts=draft?.preview.conflicts??[]
  const usePrevious=configRejected&&lists&&!busy&&<button onClick={()=>{
    rejectConfig(false);fail('');log('已确认沿用原配置和勾选范围')
  }}>沿用原配置</button>
  const problem=!db?'请选择拆分库':!info.rows?'请先导入正式拆分数据':!lists?'请在配置维护中重新加载配置':
    configRejected?'新配置未生效，请在配置维护中重新加载或确认沿用原配置':
    files.length?'请先导入或清除待导入文件':!customer?'请选择客户字段':!fields.size?'请至少选择一个输出字段':
    missingRegion?'原分区字段已不存在，请重新选择':customers.length&&!chosen.length?'请至少勾选一位客户':!output?'请选择输出目录':''
  function review() {
    if(problem||lock.current)return
    const plan:Plan={db,fieldKeys:true,selected:info.fieldKeys.filter(f=>fields.has(f)),customer,region,regionConfig:rules.regionConfig,
      start:period[0],end:period[1],names:chosen,output,separate}
    confirmFields(false);setDraft(undefined);show('preview')
    void run('预览',async id=>{
      const preview=await split<Preview>('preview',plan,id)
      setDraft({plan,preview})
    })
  }
  function deliver() {
    if(!draft||!draft.preview.rows||draft.plan.db!==db||lock.current||(conflicts.length&&!confirmed))return
    const {plan,preview}=draft
    show('');setResult(undefined);setDraft(undefined)
    void run('拆分导出',async id=>{
      log('正在导出 '+num(preview.rows)+' 行 · '+periodText(period))
      const saved=await split<SplitResult>('export',{...plan,stamp:preview.stamp},id)
      const item={...saved,output:saved.output||plan.output,when:new Date().toLocaleString('zh-CN')}
      setResult(item);setHistory(prev=>[item,...prev.slice(0,19)])
      log('导出完成，'+num(saved.rows)+' 行 · '+num(saved.files)+' 个文件。清单 '+saved.manifest)
      if(saved.folderWarning)report(saved.folderWarning)
    })
  }
  function close() {
    show('');setDraft(undefined);setCompact(undefined)
  }
  const cancellable=['迁移','导入','预检导入','预览','拆分导出','另存低内存副本'].includes(busy)
  const stopButton=cancellable&&<button disabled={stopping} onClick={cancel}>{stopping?'正在停止…':'停止任务'}</button>
  const status=<div className="line sd-status" role="status">
    {busy&&<><LoaderCircle className="spin"/><strong>正在{busy}…<TaskElapsed key={busy}/></strong></>}
    <span className={'grow clip '+(error?'error':'')} title={error||logs[0]}>{error||logs[0]||'准备就绪'}</span>
    {stopButton}
    <button className="bare" onClick={()=>show('log')}><History/>任务与记录</button>
  </div>
  const columns=info.fieldKeys.map(key=><option key={key} value={key}>{fieldName(key)}</option>)
  const message=error&&<div className="sd-error error" role="alert">{error}</div>
  const canCompact=!!db&&(info.blockBytes===undefined||info.blockBytes>32768)
  const memoryHelp=canCompact&&/内存不足|out of memory/i.test(error)&&
    <button disabled={!!busy} onClick={offerCopy}>另存低内存副本</button>
  const pickCustomers=<button onClick={()=>pickConfig('customerConfig')}>加载客户名单</button>
  const dateTitle=periodText(period)
  const openButton=<button onClick={()=>chooseDb(false)}><FolderOpen/>打开库</button>
  const newButton=<button onClick={()=>chooseDb(true)}><DatabaseZap/>新建库</button>
  const selectFiles=<button onClick={pickFiles}><FileInput/>{files.length?'重新选择':'选择 Excel'}</button>

  return <div className="sd-root">
    <fieldset className="sd-session" disabled={!!busy}>
      <div className="line sd-db">
        <Database/>
        <div className="grow">
          <div className="line">
            <strong className="clip" title={db}>{db?basename(db):'客户拆分库'}</strong>
            {db&&<small>{num(info.rows)} 行 · {num(info.batches)} 批 · {(info.bytes/1048576).toFixed(1)} MB</small>}
          </div>
          <small className="clip" title={db}>{db||'独立的 DuckDB 数据库'}</small>
        </div>
        {db&&<>
          {openButton}{newButton}
          <button onClick={()=>show('settings')}><Settings2/>配置维护</button>
          <button className={files.length?'active':''} onClick={()=>show('import')}><FileInput/>导入 Excel{files.length?' ('+files.length+')':''}</button>
        </>}
      </div>
      {error&&<div className="line sd-alert"><div className="grow">{message}</div>
        {usePrevious}
        {memoryHelp}
        <button onClick={copyProblem} title="只复制版本及当前错误，分享前请检查文件路径等信息">{copyStatus||'复制报错'}</button>
        <button className="icon" aria-label="关闭错误提示" onClick={()=>fail('')}><X/></button>
      </div>}
      {!db||!info.rows?<div className="sd-empty">
        <div className="sd-intro">
          <FileSpreadsheet/>
          <h2>{!db?'打开客户拆分库':'导入第一批正式明细'}</h2>
          <p>拆分只读取本库中已提交的批次。快速查询中的表格和临时结果不会加入拆分。</p>
          <div className="line">
            {!db?<>{openButton}{newButton}</>:<>
              <button className="primary" onClick={()=>show('import')}><FileInput/>导入 Excel</button>
              {openButton}
              <button className="bare" onClick={()=>show('settings')}><ArchiveRestore/>迁移旧 SQLite</button>
            </>}
          </div>
          <small>已有原工具的 .duckdb 库？关闭原工具后点「打开库」，无需重新导入。</small>
        </div>
      </div>:<>
        <div className="line sd-scope">
          <span className="sd-step">1</span><strong>拆分规则</strong>
          <label>客户字段
            <select title={fieldName(customer)} value={customer} onChange={e=>setCustomer(e.target.value)}>
              <option value="">请选择</option>{columns}
            </select>
          </label>
          <label>分区字段
            <select title={fieldName(region)} value={region} onChange={e=>setRegion(e.target.value)}>
              {missingRegion&&<option value={region} disabled>请重新选择</option>}
              <option value="">不分区</option>{columns}
            </select>
          </label>
          <button className={period[0]?'active':''} disabled={!info.dates.length} title={info.dates.length?'选择日期范围':'没有有效的年、月、日字段'}
            onClick={()=>show('calendar')}><CalendarDays/>{dateTitle}</button>
          {period[0]&&<button className="icon" aria-label="清除日期" onClick={()=>setPeriod(allDays)}><X/></button>}
          <small className="grow clip">{period[0]?'范围内合并':'按天分目录'} · {info.dates.length} 个业务日</small>
        </div>
        <div className="sd-panes">
          <div className="sd-box">
            <div className="line sd-label"><UsersRound/><strong className="grow">客户范围</strong>
              {customers.length>0&&<button className="bare" onClick={()=>show('settings')}>管理名单</button>}
            </div>
            {similar&&<small className="sd-scope warn">存在相似客户。请按空格和大小写分别勾选。</small>}
            {customers.length?<SplitChecks key={db+rules.customerConfig} label="客户" selected={names} items={customers} set={checkNames}/>:
              <div className="sd-center">
                <strong>{lists?'全部客户':'尚未加载配置'}</strong>
                <p>{lists?'加载名单后可选择指定客户。':'请检查名单和分区规则文件。'}</p>
                {lists?pickCustomers:<button onClick={()=>show('settings')}>配置维护</button>}
              </div>}
          </div>
          <div className="sd-box">
            <div className="line sd-label"><Columns3/><strong>输出字段</strong>
              {changes.renamed.length||changes.added.length?
                <small className="warn clip" title={[...changes.renamed,...changes.added].join('、')}>
                  {changes.renamed.length>0&&'重名列已保留原选择，请在预览中核对。'}
                  {changes.added.length>0&&'新增 '+num(changes.added.length)+' 列未自动勾选。'}
                </small>:<small>可单独选择重名列，导出沿用原表头</small>}
            </div>
            <SplitChecks key={db} label="字段" grid selected={fields} items={info.fieldKeys} labels={labels} set={checkFields}/>
          </div>
        </div>
        {result&&<div className="line sd-result">
          <CheckCircle2/><strong>已导出 {num(result.rows)} 行 · {num(result.files)} 个文件</strong>
          <span className="grow clip" title={result.manifest}>本次清单 · {result.manifest}</span>
          <button onClick={()=>openDir(result.output)} title={result.output}>打开输出目录</button>
          <button className="icon" aria-label="关闭导出结果" onClick={()=>setResult(undefined)}><X/></button>
        </div>}
        <div className="sd-bottom line">
          <span className="sd-step">2</span>
          <div className="grow">
            <div className="line"><strong>输出目录</strong>{overlapsQuery&&<strong className="warn" title="交付的 Excel 和清单会被快速查询作为普通文件收录，可能重复计数。建议更改目录。">位于查询范围内</strong>}<span className="clip" title={output}>{output}</span></div>
            <small className="clip">{problem||((chosen.length?num(chosen.length)+' 位客户':'全部客户')+' · '+num(fields.size)+' 列 · '+(period[0]?dateTitle:'按天')+' / '+(fieldName(region)||'未分区')+' / 客户.xlsx')}</small>
          </div>
          <label className={separate?'':'warn'} title="取消勾选会沿用原目录，可能覆盖之前的同组工作簿">
            <input type="checkbox" checked={separate} onChange={e=>setSeparate(e.target.checked)}/>每批新建交付目录
          </label>
          <button onClick={chooseOutput}><FolderOpen/>更改目录</button>
          <button className="primary" disabled={!!problem} onClick={review}>预览拆分</button>
        </div>
      </>}
    </fieldset>
    {status}
    {panel==='calendar'&&<SplitCalendar dates={info.dates} period={period} apply={v=>{setPeriod(v);close()}} close={close}/>}
    {panel==='import'&&importPreview&&<Modal title="核对本批导入范围" close={cancelImport} wide>
      {importPreview.undated>0&&<p className="warn">无有效日期的明细仅在再次导入文件内容完全相同的 Excel 时替换。重新保存过的 Excel 或从旧 SQLite 库迁入的无日期明细可能重复，请核对。</p>}
      <SplitImportReview db={db} files={files} preview={importPreview} back={()=>setImportPreview(undefined)}
        cancel={cancelImport} submit={()=>importFiles(false)}/>
    </Modal>}
    {panel==='import'&&!importPreview&&<Modal title="导入一批正式明细" close={cancelImport} busy={!!busy} wide>
      <div className="sd-note">
        <strong>目标拆分库</strong>　{db}
        <p>只读取本次手动选定文件的第一张工作表。程序在前 30 行中识别表头，按已保存的公式结果读取。快速查询中的表格不会自动加入。</p>
      </div>
      <fieldset className="line sd-import-pick" disabled={!!busy}>
        {selectFiles}
        <span className="grow">{files.length?'已选 '+files.length+' 份工作簿':'请一次选齐同一批次的所有 Excel 文件'}</span>
        {files.length>0&&<button className="bare" onClick={()=>setFiles([])}>清除待导入文件</button>}
      </fieldset>
      {files.length>0&&<ol className="sd-queue">{files.map(path=><li key={path} title={path}>{path}</li>)}</ol>}
      <p className="warn">本批次涉及的业务日期会整日替换原有明细，包括未再次提供的客户。当天分在多份表时，请同时选中全部文件。导入失败或提交前停止将回滚本批数据。</p>
      {message}
      {busy==='预检导入'?<div className="line" role="status">
        <LoaderCircle className="spin"/><strong>正在只读预检…<TaskElapsed/></strong>
        <span className="grow clip" title={logs[0]}>{logs[0]}</span>{stopButton}
      </div>:<div className="buttons">
        <small className="grow">先核对各日期的原有行数和本批行数，确认后才会写入。</small>
        {memoryHelp}
        <button disabled={!!busy} onClick={cancelImport}>取消导入</button>
        <button className="primary" disabled={!files.length||!!busy} onClick={checkImport}>预检导入</button>
      </div>}
    </Modal>}
    {panel==='migrate'&&<Modal title="核对迁移方向" close={close}>
      <p>从原客户拆分工具的旧 SQLite 文件只读迁入历史批次，并核对每月金额。</p>
      <p className="warn">旧库没有原 Excel 的文件指纹。迁移后再次导入原表时，无有效日期的明细会保留旧记录并追加新记录。</p>
      <strong>旧 SQLite</strong><p>{legacy}</p>
      <strong>目标拆分库</strong><p>{db}</p>
      <div className="buttons"><button onClick={close}>取消</button>
        <button className="primary" onClick={()=>importFiles(true)}>确认迁移</button>
      </div>
    </Modal>}
    {panel==='copy'&&<Modal title={compact?'低内存副本已校验':'另存低内存副本'} close={close} busy={!!busy}>
      <div className="sd-copy">
        <strong>当前原库 · {num(info.rows)} 行 · {num(info.batches)} 批</strong>
        <p className="path">{db}</p>
        {compact?<>
          <strong className="accent"><CheckCircle2/> 副本 · {num(compact.info.rows)} 行 · {num(compact.info.batches)} 批</strong>
          <p className="path">{compact.path}</p>
          <p>当前仍使用原库。切换后沿用客户范围与拆分配置，请在交付前重新核对。原库的导出记录和快速查询快照保持不变。</p>
          {!!files.length&&<p className="warn">切换会清除 {num(files.length)} 份待导入文件的选择，请在副本中重新选择并预检。</p>}
        </>:<>
          <p>将已提交的批次复制到新的 .duckdb 文件，使用 32 KiB 数据块，降低导入宽表时的内存需求。请为副本和临时文件预留磁盘空间。</p>
          <p>原库只读，已有文件不会被覆盖。校验完成后可自行切换，快速查询的快照保持不变。</p>
        </>}
        {message}
        {busy?<div className="line" role="status"><LoaderCircle className="spin"/>
          <div className="grow"><strong>正在{busy}…<TaskElapsed key={busy}/></strong>
            {busy==='另存低内存副本'&&<div>{logs[0]}</div>}
          </div>{stopButton}
        </div>:<div className="buttons">
          <button onClick={close}>{compact?'继续使用原库':'取消'}</button>
          {compact?<button className="primary" onClick={switchToCopy}>切换到副本</button>:
            <button className="primary" onClick={makeCopy}>选择位置并另存</button>}
        </div>}
      </div>
    </Modal>}
    {panel==='settings'&&<Modal title="拆分配置与维护" close={close} wide busy={!!busy}>
      <fieldset disabled={!!busy} className="sd-config">
        <div>
          <strong>客户名单 · {lists?num(customers.length)+' 个预设客户':'未加载'}</strong>
          <p className="path">{rules.customerConfig}</p>
          <div className="line">
            {pickCustomers}
            <button onClick={()=>pickConfig('customerConfig',true)}>取消名单限制</button>
          </div>
          <p>使用原工具的 customer_config.json。名称按原文匹配，区分空格和大小写。取消名单限制后预览将包含全部客户。</p>
          <strong>分区规则 · {lists?num(lists.regions.length)+' 个分区':'未加载'}</strong>
          <p className="path">{rules.regionConfig}</p>
          <div className="line">
            <button onClick={()=>pickConfig('regionConfig')}>加载分区 JSON</button>
            <button onClick={()=>pickConfig('regionConfig',true)}>恢复内置分区</button>
          </div>
          <p>{lists&&lists.regions.length?lists.regions.join('、'):'未映射的值归入「未分区」。'}</p>
          <div className="line">
            <button onClick={()=>run('重新加载',()=>loadRules(rules,currentNames()))}>重新加载配置</button>
            <button className="bare" onClick={()=>defaults&&run('恢复默认',()=>loadRules({
              customerConfig:defaults.customerConfig,regionConfig:defaults.regionConfig
            }))}>恢复两项默认配置</button>
          </div>
        </div>
        <div>
          <strong>当前拆分库 · {num(info.rows)} 行{info.blockBytes?' · '+info.blockBytes/1024+' KiB 数据块':''}</strong>
          <p className="path">{db}</p>
          {canCompact?<div className="sd-copy-offer">
            <button onClick={offerCopy}><DatabaseZap/>另存低内存副本</button>
            <p>{(info.blockBytes||0)>65536?'旧库数据块较大，导入宽表时建议使用副本。':'导入宽表遇到内存不足时，可改用小数据块。'}</p>
          </div>:<p className="accent">已使用低内存布局。</p>}
          <strong>迁移旧版客户拆分工具</strong>
          <p>仅用于原拆分工具的 splitter.sqlite3。请先新建空白拆分库，不可选择快速查询的资料库。</p>
          <button disabled={!!info.rows||!!files.length} onClick={()=>run('选择迁移文件',async()=>{
            const [path]=await splitPick('migrate')
            if(path){setLegacy(path);show('migrate')}
          })}><ArchiveRestore/>迁移旧 SQLite</button>
          <p>原有 .duckdb 文件直接点「打开库」即可。</p>
          <strong>整理事务日志</strong>
          <p>合并日志到当前数据库，保留历史明细。</p>
          <button onClick={()=>run('整理日志',async()=>{
            const next=await split<Info>('checkpoint',{db})
            populate(next,true);log('事务日志已整理')
          })}>整理日志</button>
        </div>
      </fieldset>
      {message}
      <div className="buttons"><small className="grow clip">{busy?'正在'+busy+'…':logs[0]}</small>
        {usePrevious}
        <button className="primary" disabled={!!busy} onClick={close}>完成</button>
      </div>
    </Modal>}
    {panel==='preview'&&<Modal title="核对拆分范围" close={close} wide>
      {busy&&<div className="line"><LoaderCircle className="spin"/>正在统计每个客户的明细…<TaskElapsed/><div className="grow"/>{stopButton}</div>}
      {draft&&<>
        <div className="sd-note">
          <strong>来源 · {draft.plan.db}</strong>
          <p>{dateTitle} · 按「{fieldName(draft.plan.customer)}」拆分{draft.plan.region?' · 分区字段「'+fieldName(draft.plan.region)+'」':''} · {draft.plan.names.length?num(draft.plan.names.length)+' 位指定客户':'全部客户'} · {draft.plan.selected.length} 列</p>
          {conflicts.length>0&&<div className="warn" role="alert">
            {conflicts.map(c=><p key={c.label}>「{c.label}」是重复的「{c.source}」列。原表中另有「{c.alias}」列，请核对选择。</p>)}
            <label><input type="checkbox" checked={confirmed} onChange={e=>confirmFields(e.target.checked)}/>我已核对同名列的选择</label>
          </div>}
          <div>{draft.plan.start?'仅导出日期范围内的明细，没有有效业务日期的行不会导出。':'按天分目录。没有有效业务日期的明细归入今天的目录。'}</div>
          <div>输出目录 · {draft.plan.output}</div>
          {inQueryFolder(draft.plan.output,folders)?<p className="warn" role="alert">此目录在当前快速查询的来源范围内。导出的 Excel 和清单会被当作新文件收录，可能重复计数。建议返回更改目录。</p>:
           <small>请将交付目录放在快速查询的来源文件夹之外，避免查询时重复计数。</small>}
          <strong className={draft.plan.separate?'accent':'warn'}>
            {draft.plan.separate?'本批新建独立交付目录，名称包含导出时间和批次编号。':'兼容模式 · 沿用原目录'}
          </strong>
          <details><summary>检查输出列和指定客户</summary>
            <div>{draft.plan.selected.map(fieldName).join('、')}</div>
            <p style={{whiteSpace:'pre-wrap'}}>{draft.plan.names.join('、')||'全部客户'}</p>
          </details>
        </div>
        <div className="line">
          <strong>预计导出 {num(draft.preview.rows)} 行，{num(draft.preview.files)} 个文件</strong>
          {!!draft.preview.groupCount&&<small>共 {num(draft.preview.groupCount)} 组，最大一组 {num(draft.preview.largestGroupRows)} 行{draft.preview.groupCount>draft.preview.groups.length?' · 仅显示前 100 组':''}</small>}
        </div>
        {!!draft.preview.multipartGroups&&<p className="warn">{num(draft.preview.multipartGroups)} 组超出单张工作表的容量，将自动分卷。每份最多 {num(draft.preview.maxDataRows)} 行明细，另含一行表头。预计文件数已含分卷。</p>}
        {draft.preview.rows?<div className="sd-sample previewtable">
          <table><thead><tr><th>日期目录</th><th>分区</th><th>客户</th><th>明细行数</th></tr></thead>
            <tbody>{draft.preview.groups.map((g,i)=><tr key={i}>
              <td>{g.date}</td><td title={g.region}>{g.region}</td>
              <td title={g.customer??'客户字段为空'} style={{whiteSpace:'pre'}} className={g.customer===null?'warn':''}>{g.customer??'未识别客户（空值）'}</td>
              <td>{num(g.rows)}</td>
            </tr>)}</tbody>
          </table>
        </div>:<p>没有符合条件的明细，请返回检查客户字段、名单和日期。</p>}
        {draft.plan.separate?
          <p>全部工作簿和 CSV 清单生成后，才会发布本批交付目录。停止任务不会影响之前的批次。</p>:
          <p className="warn">同日期、分区和客户的旧工作簿可能被覆盖。原目录可能保留旧文件，中途停止也可能留下部分工作簿。交付前请核对本次 CSV 清单。</p>}
      </>}
      {message}
      {!busy&&<div className="buttons">
        <button onClick={close}>返回调整</button>
        <button className="primary" disabled={!draft?.preview.rows||!!conflicts.length&&!confirmed} onClick={deliver}>确认拆分导出</button>
      </div>}
    </Modal>}
    {panel==='log'&&<Modal title="拆分任务与导出记录" close={close} wide>
      <div className="line"><strong className="grow">当前拆分库最近 20 次成功导出</strong>
        <button className="bare" disabled={!history.length} onClick={()=>setHistory([])}>清空导出记录</button>
      </div>
      <div className="sd-history">
        {!history.length&&<p>暂无成功导出记录</p>}
        {history.map(item=><div className="line" key={item.manifest}>
          <div className="grow">
            <strong>{item.when} · {num(item.files)} 个文件 · {num(item.rows)} 行</strong>
            <div>{item.manifest}</div>
          </div>
          <button onClick={()=>openDir(item.output)} title={item.output}>打开目录</button>
        </div>)}
      </div>
      <div className="line"><strong className="grow">本次会话 · 最近 200 条日志</strong>
        {stopButton}
        <button className="bare" disabled={!logs.length} onClick={()=>setLogs([])}>清空日志</button>
      </div>
      {message}
      <div className="sd-log">{logs.map((line,i)=><div key={i}>{line}</div>)}</div>
    </Modal>}
  </div>
}
