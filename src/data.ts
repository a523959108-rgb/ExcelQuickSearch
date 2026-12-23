import { invoke } from "@tauri-apps/api/core"

export interface Root { id: number; path: string }
export interface Stats {
  roots: Root[]; files: number; rows: number; issues: string[]
  skipped: number; updated: number
}
export interface Hit {
  id: number; file: string; path: string; sheet: string; block: string
  row: number; firstCol: number; headers: string[]; values: string[]
  pinned: boolean; stale: boolean
}
export interface Page { items: Hit[]; hasMore: boolean }
export interface Progress { done: number; total: number; file: string }
export type Mode = "excel" | "card" | "markdown" | "plain"
export type Format = "xlsx" | "csv"
export type Columns = Record<string, number[]>
export const limit = 200
export const api = {
  boot: () => invoke<string | null>("bootstrap"),
  choose: (existing: boolean) => invoke<string | null>("choose_library", {existing}),
  stats: () => invoke<Stats>("stats"),
  scan: (add: boolean) => invoke<Stats | null>("scan", {add}),
  remove: (id: number) => invoke<Stats>("remove_root", {id}),
  search: (query: string, offset: number) => invoke<Page>("search", {query, offset, limit}),
  pins: () => invoke<Hit[]>("pins"),
  pin: (rowIds: number[]) => invoke<void>("pin", {rowIds}),
  unpin: (pinId: number) => invoke<void>("unpin", {pinId}),
  open: (id: number, snapshot: boolean) => invoke<void>("open_source",{id, snapshot}),
  copy: (table: TableData, mode: Mode, includeHeader: boolean) =>
    invoke<void>("copy_rows", {...table, mode, includeHeader}),
  save: (table: TableData, format: Format) => invoke<string | null>("export_rows",{...table, format}),
}
export function address(row: Hit) {
  let letters = ""
  for (let c = row.firstCol; c > 0; c = Math.floor((c-1) / 26)) {
    letters = String.fromCharCode(65 + ((c-1) % 26)) + letters
  }
  return letters + row.row
}
export const basename = (s: string) => s.split(/[\\/]/).filter(Boolean).pop() || s
export const schema = (row: Hit) => JSON.stringify(row.headers)
export const visible = (row: Hit, columns: Columns) => columns[schema(row)] ?? row.headers.map((_,i) => i)
export function groupBySource(items: Hit[]) {
  const result = new Map<string, Hit[]>()
  for (const hit of items) {
    const key = JSON.stringify([hit.path,hit.sheet,hit.block,hit.headers])
    if (!result.has(key)) result.set(key,[])
    result.get(key)!.push(hit)
  }
  return [...result.entries()]
}
interface TableData { headers: string[]; rows: string[][] }
// Build an ordered union; source fields may collide with real workbook headers.
export function project(items: Hit[], columns: Columns, source: boolean): TableData {
  const names = new Set<string>()
  const maps = items.map(hit => {
    const fields = new Map<string,string>()
    for (const index of visible(hit, columns)) {
      const name = hit.headers[index]
      names.add(name)
      fields.set(name, hit.values[index])
    }
    return fields
  })
  const dataNames = [...names]
  if (source) {
    for (let title of ["来源文件","工作表","表块","原表行号"]) {
      while (names.has(title)) title += "_来源"
      names.add(title)
    }
  }
  const rows = maps.map((fields,i) => {
    const hit = items[i]
    const data = dataNames.map(title => fields.get(title) ?? "")
    if (source) data.push(hit.file,hit.sheet,hit.block,String(hit.row))
    return data
  })
  return { headers: [...names], rows }
}
