import assert from "node:assert/strict"
import {test} from "node:test"
import {columnMap,detailFields,filterGroups} from "../src/selectionColumns.ts"

const a={key:"a",headers:["编号","姓名","分区"],empty:[]}
const b={key:"b",headers:["编号","余额","分区"],empty:[]}
const union={key:"union",headers:[...a.headers,"余额"],empty:[]}

test("跨组勾选保留已消失组的列设置，清空选择或切换页签不会继承",()=>{
 const before=filterGroups(undefined,[a,b])
 const fresh=filterGroups(before,[a])
 const visible=group=>group.headers.filter(c=>c!=="分区").reverse()
 assert.deepEqual(columnMap([a],visible),{a:["姓名","编号"]})
 assert.deepEqual(columnMap([a],visible,fresh),{a:["姓名","编号"],b:["余额","编号"]})
 assert.deepEqual(columnMap([],visible,fresh),columnMap([a,b],visible))
 assert.deepEqual(columnMap([b],visible),{b:["余额","编号"]})
 assert.deepEqual(columnMap(undefined,visible),{})
})

test("合并表先筛掉含余额的来源，再选已选全部，余额字段和原顺序保留",()=>{
 const prior=filterGroups(undefined,[union])
 const narrowed={...union,empty:["余额"]}
 const visible=g=>g.headers.filter(name=>!g.empty.includes(name))
 assert.deepEqual(columnMap([narrowed],visible).union,a.headers)
 assert.deepEqual(columnMap([narrowed],visible,filterGroups(prior,[narrowed])).union,union.headers)
 assert.deepEqual(filterGroups([{...a,key:"union"}],[union]),[union])
})

test("回填钻取只显示选定字段，按列名重排，对齐异构空列，不回退泄露隐藏列",()=>{
 const h={group:"union",headers:["编号","金额","备注"],values:["001234","1200","不可展示"]}
 assert.deepEqual(detailFields(h,{union:["金额","姓名","编号"]}),[
  {name:"金额",value:"1200"},{name:"姓名",value:""},{name:"编号",value:"001234"}])
 assert.deepEqual(detailFields(h,{union:[]}),[])
 assert.equal(detailFields(h,{}).length,3)
})
