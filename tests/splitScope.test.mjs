import {test} from 'node:test'
import assert from 'node:assert/strict'
import {
  fieldLabels, restoreFields, restoreNames, saveFields, saveNames, searchKey, similarCustomers
} from '../src/splitScope.ts'

const first={fields:['客户名称','代表处','金额','金额（同名2）'],fieldKeys:['客户名称','代表处','金额','@2:金额']}
const next={fields:['客户名称','代表处','金额','金额（同名2）*','金额（同名2）'],
  fieldKeys:[...first.fieldKeys,'金额（同名2）']}
const restart=value=>JSON.parse(JSON.stringify(value))

test('S01 相似客户仅在搜索时匹配，必须明确勾选且按原值保存选择',()=>{
  const lists={customers:['A B','AB','ab'],customerStamp:'one'}
  assert.ok(similarCustomers(lists.customers))
  assert.deepEqual(lists.customers.filter(n=>searchKey(n).includes(searchKey('AB'))),lists.customers)
  assert.equal(restoreNames(lists).size,0)
  const saved=saveNames(lists,new Set(['A B']))
  assert.deepEqual(saved,{stamp:'one',positions:[0]})
  assert.deepEqual([...restoreNames(lists,restart(saved))],['A B'])
})

test('S03 重新加载、改变分区保留客户范围，名单改变后禁止沿用旧位置或自动扩大',()=>{
  const lists={customers:['甲','乙'],customerStamp:'one'}
  const saved=saveNames(lists,new Set(['甲']))
  assert.deepEqual([...restoreNames({...lists,regions:['华南']},saved)],['甲'])
  assert.throws(()=>restoreNames({customers:[],customerStamp:'empty'},saved),/取消名单限制/)
  assert.deepEqual([...restoreNames(lists,saved)],['甲'])
  assert.equal(restoreNames({customers:['乙','甲','丙'],customerStamp:'two'},saved).size,0)
  assert.equal(restoreNames(lists,saveNames(lists,new Set())).size,0)
  assert.equal(saveNames({customers:[]},new Set()),undefined)
})

test('S04 新的同名字面表头不会换走旧的重复列，跨批、重启均使用字段键',()=>{
  const saved=restart(saveFields(first,new Set(['@2:金额']),'@2:金额','@2:金额'))
  const current=restoreFields(next,saved)
  assert.deepEqual([...current.selected],['@2:金额'])
  assert.equal(current.customer,'@2:金额')
  assert.equal(current.region,'@2:金额')
  assert.equal(fieldLabels(next).get(current.customer),'金额（同名2）*')
  assert.deepEqual(current.added,['金额（同名2）'])
  assert.equal(current.renamed.length,1)
  const stillAll=restoreFields(next,saveFields(first,new Set(first.fieldKeys),'客户名称','代表处'))
  assert.deepEqual([...stillAll.selected],first.fieldKeys)
  const cleared=restoreFields(next,saveFields(first,new Set(),'客户名称',''))
  assert.equal(cleared.selected.size,0)
})

test('S05 只有初次导入推荐分区，明确不分区在切批、刷新和重启后保持',()=>{
  assert.equal(saveFields({fields:[],fieldKeys:[]},new Set(),'',''),undefined)
  const initial=restoreFields(first)
  assert.equal(initial.customer,'客户名称')
  assert.equal(initial.region,'代表处')
  const saved=saveFields(first,initial.selected,initial.customer,'')
  for(const catalog of [first,next]){
    assert.equal(restoreFields(catalog,saved).region,'')
    assert.equal(restoreFields(catalog,restart(saved)).region,'')
  }
})
