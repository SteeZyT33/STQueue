"use strict";
const statusLine=document.getElementById("pair-status"),code=document.getElementById("pair-code");
async function manage(op){
  const buttons=document.querySelectorAll(".pair-controls button");
  buttons.forEach(b=>b.disabled=true);
  try{
    const r=await fetch("/pair-review",{method:"POST",credentials:"omit",headers:{"Content-Type":"application/octet-stream","X-STQueue":"pair-review"},body:new TextEncoder().encode(op)});
    if(!r.ok)throw Error();
    if(op==="pair"||op==="pair-pi"){
      const img=new DOMParser().parseFromString(await r.text(),"image/svg+xml").documentElement;
      if(img.localName!=="svg")throw Error();
      img.setAttribute("class","qr");code.replaceChildren(img);
      statusLine.textContent=(op==="pair"?"File approval QR":"Pi approval QR")+" · Scan privately. Replaces previous access of this type. Valid for up to one hour.";
    }else{
      const img=document.createElement("img");img.className="qr";img.alt="Read-only pairing";img.src="/pair.svg";
      code.replaceChildren(img);statusLine.textContent=(op==="revoke"?"File approval":"Pi")+" access revoked. This code is read-only.";
    }
  }catch{statusLine.textContent="Could not confirm the change. Check the phone viewer on this PC."}
  finally{buttons.forEach(b=>b.disabled=false)}
}
document.getElementById("pair-pi").onclick=()=>manage("pair-pi");
document.getElementById("revoke-pi").onclick=()=>manage("revoke-pi");
document.getElementById("pair-review").onclick=()=>manage("pair");
document.getElementById("revoke-review").onclick=()=>manage("revoke");
