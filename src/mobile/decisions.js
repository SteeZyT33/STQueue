"use strict";
window.Decisions=(()=>{
 const panel=()=>document.getElementById("decisions");
 const element=(tag,text,cls="")=>{const e=document.createElement(tag);e.className=cls;e.textContent=text;return e};
 let key=null,selected="",sending=false,online=false,pairs="",requests=[],message="",finished="";
 const pair=hex=>{key=Uint8Array.from(hex.match(/../g),s=>parseInt(s,16))};
 const reset=()=>{key?.fill(0);key=null;requests=[];pairs="";online=false;selected="";message="";finished="";draw()};
 async function submit(ticket,decision){
   if(!key||!online||sending)return;
   const action=requests.find(a=>a.pause.ticket===ticket);
   if(!action||action.pause.expires<=Date.now()/1000)return;
   const captured=key;
   sending=true;draw();
   try{
     const nonce=nacl.randomBytes(24);
     const sealed=nacl.secretbox(new TextEncoder().encode(JSON.stringify({ticket,decision})),nonce,captured);
     const data=new Uint8Array(24+sealed.length);data.set(nonce);data.set(sealed,24);
     const r=await fetch("/decision",{method:"POST",credentials:"omit",cache:"no-store",body:data,
       headers:{"Content-Type":"application/octet-stream","X-STQueue":"decision",Authorization:"Bearer "+pairs.split(".")[0]},signal:AbortSignal.timeout(6000)});
     if(!r.ok)throw Error();
     const out=new Uint8Array(await r.arrayBuffer());
     const reply=nacl.secretbox.open(out.slice(24),out.slice(0,24),captured);
     if(!reply||reply.length!==25||!nacl.verify(reply.slice(0,24),nonce))throw Error();
     if(key!==captured)return;
     finished=ticket;
     message=reply[24]?(decision==="approve"?"Approved once":"Denied")+" · "+action.id+" · "+action.pause.target:"Request expired or already decided.";
   }catch{if(key===captured)message="Decision unconfirmed. Refresh and check the request. Approval pairing may have expired."}
   finally{sending=false;selected="";draw()}
 }
 function draw(){
   const host=panel();if(!host)return;
   const waiting=requests.filter(a=>a.pause.ticket!==finished);
   host.replaceChildren();host.hidden=!message&&!waiting.length&&!key;
   if(key)host.append(element("div","Approval pairing · "+(online?"Connected":"Offline"),"gp-mode"));
   if(message){
     const report=element("button",message+"  ×","gp-message");report.onclick=()=>{message="";draw()};host.append(report);
   }
   for(const a of waiting){
     const p=a.pause,box=element("article","","gp-card"),time=element("span","","gp-time");time.dataset.deadline=p.expires;
     const why=({read:"Outside read scope",write:"Outside write scope",both:"Outside read and write scopes"})[p.reason];
     const head=element("div","","gp-head");head.append(element("strong",why||"Action paused"),time);
     box.append(head,element("p",[a.id,a.location,a.node].join(" · ")),element("small",a.repo),
        element("b",({read:"Read file",edit:"Edit file",write:"Write file"})[p.action]||"Unknown operation"),element("code",p.target));
     const scope=a.guard||{};
     const scopeName=v=>v==="."?"whole repository":!v||v==="none"?"ask every time":v;
     box.append(element("small","Read · "+scopeName(scope.read)),element("small","Write · "+scopeName(scope.write)));
     if(why)box.append(element("small","Paused for this file only","gp-limit"));
     if(!key)box.append(element("p","Read-only pairing. Scan the approval QR from Connect on your PC."));
     else if(!online)box.append(element("p","Waiting for a fresh connection."));
     else{
       const confirm=selected===p.ticket;
       if(confirm)box.append(element("p","Allow this file operation once? The agent’s own permission checks still apply."));
       const buttons=element("div","","gp-buttons"),yes=element("button",confirm?"Confirm once":"Approve once","gp-yes"),no=element("button",confirm?"Cancel":"Deny","gp-no");
       yes.disabled=no.disabled=sending;
       yes.onclick=()=>{if(confirm)submit(p.ticket,"approve");else{selected=p.ticket;draw()}};
       no.onclick=()=>{if(confirm){selected="";draw()}else submit(p.ticket,"deny")};
       buttons.append(no,yes);box.append(buttons);
     }
     host.append(box);
   }
   tick();
 }
 function tick(){
   for(const stamp of document.querySelectorAll(".gp-time")){
     const left=Math.ceil(+stamp.dataset.deadline-Date.now()/1000);
     stamp.textContent=left>0?left+"s left":"Expired";
     if(left<=0)stamp.closest(".gp-card").querySelectorAll("button").forEach(b=>b.disabled=true);
   }
 }
 setInterval(tick,1000);
 function render(registry,pairing){
   online=true;pairs=pairing;
   requests=(registry?.agents||[]).filter(a=>a.pause?.state==="waiting"&&a.pause.ticket);
   if(!requests.some(a=>a.pause.ticket===selected))selected="";
   draw();
 }
 return {pair,reset,render,offline(){online=false;selected="";draw()}};
})();
