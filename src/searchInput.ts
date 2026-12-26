import type {Query} from "./data"

export const single=(q:Query,query:string):Query=>{
 const {entries,withinQuery,returnColumns,columnFilter,columnExact,matchMode,mode,part,filters,filtersLocked,sort,expandPrimary,...rest}=q
 return {...rest,query,...filtersLocked&&filters?.length?{filters,filtersLocked}: {},...expandPrimary&&query===q.query?{expandPrimary}: {}}
}

// A scope or display click can arrive before the 150 ms keyword debounce.
// Commit the input and the click together, but never replace an intentional query.
export function withPendingInput(previous:Query,next:Query,input:string):Query{
 if(input===previous.query||next.query!==previous.query||previous.entries||next.entries||previous.linkedCell||next.linkedCell)return next
 const q=single(next,input)
 if(next.filters!==previous.filters&&next.filters?.length)q.filters=next.filters
 if(next.sort!==previous.sort&&next.sort)q.sort=next.sort
 return q
}
