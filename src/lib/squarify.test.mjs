import {test} from 'node:test'
import assert from 'node:assert/strict'
import {squarify} from './squarify.ts'
test('area, bounds, no overlap',()=>{
for(const [w,h] of [[800,550],[200,600],[1,1]]){
const nodes=[0,1,1,2,3,5,8,13,21,34,55].map(bytes=>({bytes}))
const boxes=squarify(nodes,w,h)
assert.equal(boxes.length,10)
boxes.forEach(({node,x,y,w:a,h:b},i)=>{
assert.ok(Math.abs(a*b/(w*h)-node.bytes/143)<1e-8)
assert.ok(x>=0&&y>=0&&x+a<=w+1e-8&&y+b<=h+1e-8)
for(const p of boxes.slice(0,i))assert.ok(x+a<=p.x+1e-8||p.x+p.w<=x+1e-8||y+b<=p.y+1e-8||p.y+p.h<=y+1e-8)
})}})