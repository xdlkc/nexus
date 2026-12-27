import{c as f,r as e}from"./orbit-EhEE46O1.js";import{N as d}from"./index-D6VU93_P.js";/**
 * @license lucide-react v1.67.0 - ISC
 *
 * This source code is licensed under the ISC license.
 * See the LICENSE file in the root directory of this source tree.
 */const i={name:"copy",size:24,node:[["rect",{width:"14",height:"14",x:"8",y:"8",rx:"2",ry:"2",key:"17jyea"}],["path",{d:"M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",key:"zix9uf"}]]};i.node;const L=f(i);function l(t,r,s,a){const o=()=>!t&&(!r||window.confirm(s)),n=e.useRef({canLeave:o,onClose:a});return e.useLayoutEffect(()=>{n.current={canLeave:o,onClose:a}}),e.useLayoutEffect(()=>d(window,()=>n.current.canLeave(),()=>n.current.onClose()),[]),e.useLayoutEffect(()=>{if(!r&&!t)return;const c=u=>{u.preventDefault(),u.returnValue=!0};return window.addEventListener("beforeunload",c),()=>window.removeEventListener("beforeunload",c)},[r,t]),o}export{L as C,l as u};
