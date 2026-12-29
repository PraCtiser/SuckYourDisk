export type Box={x:number,y:number,w:number,h:number}
export function squarify<T extends {bytes:number}>(nodes:T[],w:number,h:number,x=0,y=0){
const result:(Box&{node:T})[]=[]
const sorted=nodes.filter(n=>n.bytes>0).sort((a,b)=>b.bytes-a.bytes)
const scale=w*h/sorted.reduce((s,n)=>s+n.bytes,0)
let i=0
while(i<sorted.length&&w>0&&h>0){
const vertical=w>=h,side=Math.min(w,h),first=sorted[i].bytes*scale
let sum=0,worst=Infinity,end=i
while(end<sorted.length){
const last=sorted[end].bytes*scale,total=sum+last
const ratio=Math.max(side*side*first/(total*total),total*total/(side*side*last))
if(ratio>worst)break
sum=total;worst=ratio;end++
}
const width=sum/side
let offset=0
while(i<end){const node=sorted[i++],length=node.bytes*scale/width
result.push(vertical?{node,x,y:y+offset,w:width,h:length}:{node,x:x+offset,y,w:length,h:width})
offset+=length}
if(vertical){x+=width;w-=width}else{y+=width;h-=width}
}
return result
}