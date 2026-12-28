const assert=require('node:assert/strict'),{launch}=require('./bridge.cjs')

// Stable value selection, deliberately independent of filesystem iteration order.
async function choose(select,label){
 const value=await select.locator('option').filter({hasText:label}).first().getAttribute('value')
 await select.selectOption(value)
}
async function run(kind){
 const version=kind==='V01'
 const {p,browser,rpc,errors}=await launch(version?'versions':'cmp',kind==='L02'?1024:1440,kind==='L02'?680:880)
 const click=label=>p.getByRole('button',{name:label,exact:true}).first().click()
 const label=name=>p.getByLabel(name,{exact:true})
 try{
  if(version){
   await click('多版本对比')
   await click('逐版本指定对应列')
   await p.getByRole('checkbox',{name:'CRM 机会点编码',exact:true}).check()
   await click('开始对比')
   await click('检查同名工作表')
   const overview=p.locator('.v-overview')
   await overview.getByText(/已检查 2 \/ 3/).waitFor()
   for(const sheet of ['甲区','乙区']){
    assert.match(await overview.locator('button').filter({hasText:sheet}).innerText(),/未变/)
   }
   assert.match(await overview.innerText(),/丙区 · 待选择主字段/)
   await label('切换各版本的同名工作表').selectOption('乙区')
   await p.waitForFunction(()=>window.calls.some(a=>a.args?.op==='versions'&&a.args.args.sources[0].sheet==='乙区'&&a.args.args.limit!==1))
   await p.locator('.vg-state.same').nth(1).waitFor()
   const plans=await p.evaluate(()=>window.calls.filter(a=>a.args?.op==='versions').map(a=>a.args.args))
   for(const plan of plans){
    assert.deepEqual(plan.keys,['CRM 机会点编码'])
    assert.deepEqual(plan.sources.map(s=>s.mappedKeys[0]).sort(),['CRM 机会点编码','机会点编码'])
    assert.ok(plan.sources.every(s=>s.sheet!=='丙区'))
   }
  }else if(kind==='B01'){
   await click('批量查询')
   const mode=label('批量模式')
   await mode.selectOption('reconcile')
   const t=p.locator('textarea').first()
   await t.fill('HT-001\t甲公司\nHT-999\t乙公司')
   await p.getByLabel('请选择关键词列').selectOption('1')
   await mode.selectOption('lookup')
   await t.press('Control+Enter')
   await p.getByRole('button',{name:'未命中 0 词',exact:true}).waitFor()
   const req=await p.evaluate(()=>window.calls.find(a=>a.args?.args?.entries))
   assert.deepEqual(req.args.args.entries,['HT-001','HT-999'])
  }else{
   await click('左右联查')
   await choose(label('联查主表'),'1主表.xlsx')
   if(kind==='L03'){
    // Hold the first menu read so cancellation and stale response handling
    // are exercised even with the single-row fixture.
    await p.evaluate(()=>{
     const real=window.__eqsRust
     window.__eqsRust=async(cmd,args)=>{
      if(args?.op==='lookup_values'&&!args.args.searchValue&&!window.held){
       window.held=args.args.screenId
       await new Promise(res=>{window.releaseValues=res})
      }
      return real(cmd,args)
     }
    })
    await p.getByRole('button',{name:'筛选主表列 合同ID',exact:true}).click()
    const panel=p.getByRole('dialog')
    await p.waitForFunction(()=>window.held)
    await panel.locator('input').first().fill('HT-001')
    await panel.getByText('HT-001',{exact:true}).waitFor()
    await p.waitForFunction(()=>window.calls.some(a=>a.args?.op==='cancel_screen'&&a.args.args.screenId===window.held))
    await p.evaluate(()=>window.releaseValues())
    await panel.locator('.ls-choices label').filter({hasText:'HT-001'}).locator('input').check()
    await click('应用筛选')
    await p.getByText('合同ID = HT-001',{exact:true}).first().waitFor()
    await p.waitForFunction(()=>window.calls.some(a=>a.args?.op==='search'&&a.args.args?.sourceFilters?.[0]?.values[0]==='ht-001'))
    await click('清空列筛选')
    await p.locator('.lookup-source td button[title="HT-001"]').first().waitFor()
   }else if(kind==='L01'){
    await p.locator('.lookup-source td button[title="HT-001"]').first().click()
    const choices=p.getByRole('dialog').locator('label')
    await choices.filter({hasText:'合同ＩＤ'}).first().waitFor()
    const picked=choices.filter({hasText:'合同ID'})
    assert.equal(await picked.count(),2)
    for(const row of await choices.filter({hasText:'合同ＩＤ'}).all())await row.locator('input').uncheck()
    for(const row of await picked.all())await row.locator('input').check()
    await click('确认并联查')
    await p.waitForFunction(()=>window.calls.some(a=>a.args?.op==='search'&&a.args.args?.linkedCell?.targetRefs?.length))
    const args=await p.evaluate(()=>window.calls.findLast(a=>a.args?.op==='search'&&a.args.args?.linkedCell)?.args.args)
    assert.deepEqual(args.linkedCell.targetRefs.map(r=>r.name),['合同ID','合同ID'])
    const result=await rpc('engine_cmd',{op:'search',args})
    assert.equal(result.total,1)
    assert.equal(result.items[0].sheet,'收款')
    assert.ok(!result.items[0].values.includes('HT-999'))
   }else{
    await click('批量比对')
    await label('主表比对列').selectOption(kind==='L02'?'客户':'客户名称')
    await choose(label('比对目标表'),'2对照.xlsx')
    await label('目标比对列').selectOption('客户名称/编码')
    if(kind==='L02name')await label('混合列取值').selectOption('name')
    await p.locator('.al-preview').getByText(/甲公司 \/ A001 → 甲公司/).waitFor()
    if(kind==='L02'){
     // Force a long request. A late rejection must never start a second
     // (plain mode) comparison or replace the next successful page.
     await p.evaluate(()=>{
      const bridge=window.__TAURI_INTERNALS__,invoke=bridge.invoke
      let blocked,stop,armed=true
      window.blockNextPage=()=>{armed=true}
      bridge.invoke=async(command,msg)=>{
       if(command==='engine_cmd'){
        if(armed&&['align','align_prepare','align_page'].includes(msg?.op)){
         armed=false;blocked=msg.args.comparisonId
         return new Promise((_,reject)=>{stop=()=>reject(Error('比对已停止'))})
        }
        if(msg?.op==='align_progress'&&blocked&&msg.args.comparisonId===blocked)
         return {stage:'target',done:8192,total:10000000}
        if(msg?.op==='align_cancel'&&blocked&&msg.args.comparisonId===blocked){
         window.stopped=blocked
         blocked=null
         setTimeout(stop,120)
         return null
        }
       }
       return invoke(command,msg)
      }
     })
     await click('开始比对')
     await p.getByText('正在读取目标表 · 8,192 / 10,000,000 行').waitFor()
     await click('停止比对')
     await p.getByText('已停止比对',{exact:true}).waitFor()
     assert.ok(await p.evaluate(()=>window.stopped))
    }
    await click('开始比对')
    await p.getByText('1 条匹配明细 · 1 条独立目标记录',{exact:true}).waitFor()
    await label('目标表明细').getByText('HT-999',{exact:true}).first().waitFor()
    if(kind==='L02')assert.ok(await p.evaluate(()=>{
     const requests=window.calls.filter(a=>['align','align_prepare'].includes(a.args?.op))
     return requests.length===1&&requests[0].args.args.comparisonId!==window.stopped
    }))
    if(kind==='L02'){
     const size=label('比对每页行数')
     assert.equal(await size.inputValue(),'50')
     await p.evaluate(()=>window.blockNextPage())
     await size.selectOption('100')
     await p.getByText('正在读取目标表 · 8,192 / 10,000,000 行').waitFor()
     await click('停止比对')
     await p.getByText('已停止比对，仍显示上一次结果',{exact:true}).waitFor()
     assert.equal(await size.inputValue(),'50')
     await label('目标表明细').getByText('HT-999',{exact:true}).first().waitFor()
     await size.selectOption('100')
     await p.waitForFunction(()=>document.querySelector('[aria-label="比对每页行数"]').value==='100')
    }
   }
  }
  assert.deepEqual(errors,[])
  console.log('PASS',kind)
 }catch(e){
  console.error('FAIL',kind,e.message,(await p.locator('body').innerText()).slice(-650))
  process.exitCode=1
 }finally{await browser.close()}
}
;(async()=>{for(const name of (process.argv.slice(2).length?process.argv.slice(2):['B01','L01','L02','L02name','L03','V01']))await run(name)})()
