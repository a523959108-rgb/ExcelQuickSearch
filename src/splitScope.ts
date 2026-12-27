// Display labels may move when another file brings in a literal header such
// as 金额（同名2）. Only the warehouse catalog key identifies a column.
type Catalog = {fields:string[],fieldKeys:string[]}
export type FieldScope = {columns:[string,string][],selected:string[],customer:string,region:string}
export type Lists = {customers:string[],customerStamp:string,regions:string[]}
export type NameScope = {stamp:string,positions:number[]}

export const fieldLabels = (info:Catalog) =>
  new Map(info.fieldKeys.map((key,i)=>[key,info.fields[i]]))

export function saveFields(info:Catalog,selected:Set<string>,customer:string,region:string):FieldScope|undefined {
  if(!info.fieldKeys.length)return
  return {columns:[...fieldLabels(info)],selected:[...selected],customer,region}
}

export function restoreFields(info:Catalog,previous?:FieldScope) {
  const labels=fieldLabels(info)
  const suggest=(choices:string[])=>choices.find(key=>labels.has(key))||''
  const old=new Map(previous?.columns)
  // An empty string means the operator explicitly chose 不分区. Suggest
  // columns only when this is the first populated catalog for this library.
  const customer=previous?previous.customer:suggest(['客户名称','客户'])
  const region=previous?previous.region:suggest(['代表处','区域','分区'])
  const selected=new Set((previous?.selected??info.fieldKeys).filter(key=>labels.has(key)))
  const renamed:string[]=[],added:string[]=[]
  for(const [key,label] of labels){
    const before=old.get(key)
    if(previous&&!before)added.push(label)
    if(before&&before!==label&&(selected.has(key)||customer===key||region===key))
      renamed.push('「'+before+'」现显示为「'+label+'」')
  }
  return {customer:labels.has(customer)?customer:'',region,selected,renamed,added}
}

export const searchKey=(name:string)=>name.replace(/\s+/g,'').toLowerCase()
export function similarCustomers(customers:string[]) {
  return customers.length!==new Set(customers.map(searchKey)).size
}

// Save positions tied to the exact ordered list, without copying customer
// names to local storage. A changed list must never reuse old positions.
export function saveNames(lists:Lists|undefined,selected:Set<string>):NameScope|undefined {
  if(!lists?.customers.length)return
  const positions:number[]=[]
  lists.customers.forEach((name,i)=>{if(selected.has(name))positions.push(i)})
  return {stamp:lists.customerStamp,positions}
}

export function restoreNames(lists:Lists,previous?:NameScope) {
  const {customers,customerStamp}=lists
  if(previous&&!customers.length)
    throw Error('原客户名单已变为空名单。请检查配置，或明确选择「取消名单限制」后再预览全部客户。')
  if(previous){
    if(previous.stamp!==customerStamp||!Array.isArray(previous.positions))return new Set<string>()
    const positions=new Set(previous.positions)
    return new Set(customers.filter((_,i)=>positions.has(i)))
  }
  // Similar names are separate choices. Require an explicit selection on
  // first load so an apparently single match cannot include a second party.
  return new Set(similarCustomers(customers)?[]:customers)
}
