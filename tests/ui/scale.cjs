// The real data path is exercised in verify_scale.py and desktop::split::scale.
// Replay IPC totals here so the UI never needs a million-row JS fixture.
const assert=require('node:assert/strict')
const {launch}=require('./bridge.cjs')

async function run(){
 const {p,browser,errors}=await launch('collect',1280,780)
 const button=name=>p.getByRole('button',{name,exact:true})
 const expect=async text=>p.getByText(text,{exact:false}).first().waitFor()
 const history=()=>p.evaluate(()=>window.largeCalls)
 try{
  await p.evaluate(()=>{
   const native=window.__TAURI_INTERNALS__.invoke
   const fields=['客户名称','CRM 机会点编码','金额']
   const db='D:\\正式数据\\历史.duckdb'
   window.largeCalls=[]
   let rejectJob
   window.__TAURI_INTERNALS__.invoke=async(command,args={})=>{
    if(command==='split_op'){
     const {op,args:plan}=args
     window.largeCalls.push({op,plan})
     if(op==='defaults')return {db,exists:true,customerConfig:'',regionConfig:'',output:'D:\\交付'}
     if(op==='info')return {fields,fieldKeys:fields,dates:['2026-04-01','2026-04-20'],rows:10000000,bytes:266000000,batches:10}
     if(op==='config')return {customers:[],customerStamp:'all',regions:[]}
     if(op==='preview')return {
      rows:10000000,files:102,conflicts:[],stamp:'preview-v1',groupCount:101,
      largestGroupRows:2000000,multipartGroups:1,maxDataRows:1048575,
      groups:Array.from({length:100},(_,i)=>({date:'2026',region:'北区',customer:'客户'+i,rows:80000}))
     }
     if(op==='export')return {rows:10000000,files:102,manifest:'D:\\交付\\明细.csv'}
     throw Error(op)
    }
    if(command==='index_split_source'){
     window.largeCalls.push({op:command,plan:args})
     return new Promise((resolve,reject)=>{rejectJob=reject})
    }
    if(command==='cancel_split_source'){
     window.largeCalls.push({op:command,plan:args})
     rejectJob('测试取消，旧快照已保留')
     return
    }
    return native(command,args)
   }
  })
  await button('数据拆分').click()
  await button('预览拆分').click()
  await expect('预计导出 10,000,000 行，102 个文件')
  await expect('共 101 组，最大一组 2,000,000 行')
  await expect('仅显示前 100 组')
  await expect('1 组超出单张工作表的容量')
  await expect('每份最多 1,048,575 行明细')
  assert.equal(await p.locator('.previewtable tbody tr').count(),100)
  await button('确认拆分导出').click()
  await button('打开输出目录').waitFor()
  const calls=await history()
  const preview=calls.find(c=>c.op==='preview').plan
  assert.equal(preview.db,'D:\\正式数据\\历史.duckdb')
  assert.deepEqual(preview.selected,['客户名称','CRM 机会点编码','金额'])
  assert.deepEqual(calls.find(c=>c.op==='export').plan,{...preview,stamp:'preview-v1'})
  await button('快速查询').click()
  await p.getByTitle('添加只读拆分库或手动刷新快照',{exact:true}).click()
  await expect('快照仅手动更新')
  await expect('校验通过后才会替换旧快照')
  assert.equal((await history()).filter(c=>c.op==='index_split_source').length,0)
  await button('加入查询来源').click()
  await button('取消任务').waitFor()
  const jobs=(await history()).filter(c=>c.op==='index_split_source')
  assert.equal(jobs.length,1)
  assert.equal(jobs[0].plan.db,preview.db)
  assert.ok(jobs[0].plan.dbId)
  const taskId=jobs[0].plan.taskId
  assert.ok(taskId)
  const update=(done,id=taskId,finishing=false)=>p.evaluate(payload=>window.fire('split-source-progress',payload),
    {done,total:10000000,taskId:id,finishing})
  await update(2500000)
  await expect('2,500,000 / 10,000,000 行 · 25%')
  await update(10000000)
  await expect('已读取 10,000,000 行，正在校验并整理快照')
  await button('取消任务').click()
  await expect('测试取消，旧快照已保留')
  const stopped=(await history()).filter(c=>c.op==='cancel_split_source')
  assert.equal(stopped.length,1)
  assert.equal(stopped[0].plan.taskId,taskId)
  await button('加入查询来源').click()
  await button('取消任务').waitFor()
  const next=(await history()).filter(c=>c.op==='index_split_source').at(-1).plan.taskId
  assert.notEqual(next,taskId)
  await update(10000000,taskId,true)
  await update(5000000,next)
  await expect('5,000,000 / 10,000,000 行 · 50%')
  assert.ok(await button('取消任务').isEnabled())
  await update(10000000,next,true)
  await expect('此阶段无法取消')
  assert.ok(await button('取消任务').isDisabled())
  assert.deepEqual(errors,[])
  console.log('PASS scale UI — preview, multipart summary, separate plans, manual snapshot, verification and cancellation')
 }finally{
  await browser.close()
 }
}
run().catch(e=>{console.error(e);process.exitCode=1})
