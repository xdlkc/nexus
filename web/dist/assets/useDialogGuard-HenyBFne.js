import{i as f,r as e,B as d}from"./index-C6bhB2m_.js";/**
 * @license lucide-react v1.67.0 - ISC
 *
 * This source code is licensed under the ISC license.
 * See the LICENSE file in the root directory of this source tree.
 */const i={name:"copy",size:24,node:[["rect",{width:"14",height:"14",x:"8",y:"8",rx:"2",ry:"2",key:"17jyea"}],["path",{d:"M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",key:"zix9uf"}]]};i.node;const L=f(i);function l(t,n,s,o){const r=()=>!t&&(!n||window.confirm(s)),a=e.useRef({canLeave:r,onClose:o});return e.useLayoutEffect(()=>{a.current={canLeave:r,onClose:o}}),e.useLayoutEffect(()=>d(window,()=>a.current.canLeave(),()=>a.current.onClose()),[]),e.useLayoutEffect(()=>{if(!n&&!t)return;const c=u=>{u.preventDefault(),u.returnValue=!0};return window.addEventListener("beforeunload",c),()=>window.removeEventListener("beforeunload",c)},[n,t]),r}export{L as C,l as u};
