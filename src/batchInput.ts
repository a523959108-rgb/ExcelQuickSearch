import type {Alias,Source} from "./data"

type Options={fill:boolean;column:string;tabs:boolean;commas:boolean;semi:boolean;header?:boolean}
type Parsed={entries:string[];width:number;error:string;pick:boolean;first:string[];samples:string[]}

// One spreadsheet cell may span several physical lines. A trailing row
// delimiter terminates the last record and must not append a phantom input.
function readCells(text:string,separators:string){
 const rows:string[][]=[]
 let row:string[]=[],cell="",quoted=false,closed=false
 const finishCell=()=>{row.push(cell);cell="";closed=false}
 const finishRow=()=>{finishCell();rows.push(row);row=[]}
 const issue=(reason:string)=>({rows:[],error:"第 "+(rows.length+1)+" 行第 "+(row.length+1)+" 列"+reason})
 for(let i=0;i<text.length;i++){
  const c=text[i]
  if(quoted){
   if(c!=='"')cell+=c
   else if(text[i+1]==='"'){cell+='"';i++}
   else {quoted=false;closed=true}
  }else if(c==="\n")finishRow()
  else if(separators.includes(c))finishCell()
  else if(closed)return issue("的结束引号后有多余字符")
  else if(!cell&&c==='"')quoted=true
  else cell+=c
 }
 if(quoted)return issue("的引号未闭合")
 if(text&&!text.endsWith("\n"))finishRow()
 return {rows,error:""}
}

export function parseBatch(raw:string,o:Options):Parsed{
 const text=raw.replace(/^\uFEFF/,"").replace(/\r\n?/g,"\n")
 const extra=(o.commas?",，":"")+(o.semi?";；":"")
 const result=(parsed:ReturnType<typeof readCells>,choose:boolean):Parsed=>{
  const {rows}=parsed
  const width=rows.reduce((max,r)=>Math.max(max,r.length),1)
  const pick=choose&&(width>1||+o.column>width)
  const index=Number(o.column)-1
  const error=parsed.error||(!pick?"":index>=width?"原第 "+o.column+" 列不存在，请重新选列":
   !Number.isInteger(index)||index<0?"请选择关键词列":"")
  const data=o.header?rows.slice(1):rows
  return {width,pick,error,first:rows[0]??[],samples:data[0]??[],
    entries:error?[]:pick?data.map(r=>r[index]??""):data.flat()}
 }
 // A rectangular Excel paste takes precedence over optional text delimiters.
 // Otherwise a comma in a pasted business code would silently shift the output.
 if(!o.fill){
  return result(readCells(text,(o.tabs?"\t":"")+extra),false)
 }
 const first=readCells(text,"\t")
 if(extra&&!text.includes("\t")&&!(+o.column>1))return result(readCells(text,extra),false)
 return result(first,true)
}

// Choose headers without turning punctuation in a real column name into several fields.
export const encodeFields=(fields:string[])=>fields.map(v=>encodeBatch([v])).join("，")
export function readFields(s:string){
 const parsed=readCells(s,",，;；")
 return {fields:parsed.rows.flat().map(v=>v.trim()).filter(Boolean),error:parsed.error}
}

export const encodeBatch=(entries:string[])=>entries.map(v=>!v||/["\n\r\t,，;；]/.test(v)?'"'+v.replaceAll('"','""')+'"':v).join("\n")

// Keep the same full-width conversion as engine/query.rs. Avoid NFKC changing
// unrelated business codes (for example a circled digit and the digit itself).
export const foldBatch=(value:string)=>value.replace(/[！-～]/g,c=>String.fromCharCode(c.charCodeAt(0)-0xfee0)).replaceAll("　"," ").toLowerCase()

function columnsFor(source:Source,key:string,aliases:Alias[]){
 if(!key)return source.headers
 if(key.startsWith("="))return source.headers.filter(h=>foldBatch(h)===key.slice(1))
 let best=-1
 const names=new Set<string>()
 for(const a of aliases){
  if(foldBatch(a.name)!==key||a.workspaceId&&a.workspaceId!==source.workspaceId||a.fileId&&a.fileId!==source.fileId||
   a.sheet&&a.sheet!==source.sheet||a.block&&a.block!==source.block)continue
  const rank=(a.workspaceId?1:0)+(a.fileId?2:0)+(a.sheet?4:0)+(a.block?8:0)
  if(rank<best)continue
  if(rank>best){names.clear();best=rank}
  for(const name of a.columns)names.add(foldBatch(name))
 }
 const alt=new Map([["客户","公司名称"],["合同号","合同编号"],["订单号","订单编号"]]).get(key)
 return source.headers.filter(h=>{
  const n=foldBatch(h)
  return best>=0?names.has(n):n.includes(key)||!!alt&&n.includes(alt)
 })
}

export function inspectBatchColumns(catalog:Source[],aliases:Alias[],field:string,strict:boolean,returns:string[]){
 const value=foldBatch(field.trim())
 const key=strict&&value&&!value.startsWith("=")?"="+value:value
 const matched=new Set<string>(),available=new Set<string>(),options=new Set<string>()
 let tables=0
 for(const source of catalog){
  const cols=columnsFor(source,key,aliases)
  if(!cols.length)continue
  tables++
  for(const c of cols)matched.add(c)
  for(const h of source.headers){
   available.add(foldBatch(h))
   options.add(h)
  }
 }
 const missing=returns.filter(h=>!available.has(foldBatch(h)))
 const repeat=new Set(returns.map(foldBatch)).size!==returns.length
 const fieldError=!catalog.length?"当前范围没有可用表，请检查来源":value&&!matched.size?"找不到匹配列「"+field+"」":""
 const returnError=repeat?"回填列重名，请修改":missing.length?"可匹配的表中缺少回填列「"+missing.join("、")+"」":""
 return {matched:[...matched],fieldError,returnError,tables,options:[...options]}
}
