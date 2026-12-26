import test from 'node:test'
import assert from 'node:assert/strict'
import {inQueryFolder} from '../src/outputLocation.ts'

test('交付目录与查询目录按路径段匹配，避免同名开头误报',()=>{
 const roots=['D:\\资料\\CRM\\','E:\\', '\\\\server\\data\\源']
 for(const path of ['d:/资料/crm','D:\\资料\\CRM\\交付\\12月','E:\\其他', '\\\\?\\D:\\资料\\Crm\\副本','\\\\?\\UNC\\server\\DATA\\源\\北区'])assert.ok(inQueryFolder(path,roots),path)
 for(const path of ['', 'D:\\资料', 'D:\\资料\\CRM导出','D:\\资料\\CRM\\..\\交付','D:\\资料\\北区','\\\\server\\data\\另一个目录'])assert.ok(!inQueryFolder(path,roots),path)
 assert.equal(inQueryFolder('D:\\资料',[""]),false)
})
