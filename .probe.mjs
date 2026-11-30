import { chromium } from "playwright-core";
const EDGE="C://Program Files (x86)//Microsoft//Edge//Application//msedge.exe";
const b=await chromium.launch({executablePath:EDGE,headless:true});
const p=await b.newPage({viewport:{width:1440,height:900}});
await p.goto("http://localhost:1420/",{waitUntil:"networkidle"});
await p.waitForTimeout(1500);
const r=await p.evaluate(()=>{
 const g=document.querySelector(".grid-scroll");
 const vg=document.querySelector(".virtual-grid");
 return {gridH:g?.clientHeight, gridW:g?.clientWidth, vgH:vg?.style.height, cards:document.querySelectorAll(".mod-card").length, rows:document.querySelectorAll(".virtual-row").length};
});
console.log(JSON.stringify(r));
await b.close();
