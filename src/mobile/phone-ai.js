"use strict";
window.PhoneAI=(()=>{
  const encode=new TextEncoder(),decode=new TextDecoder();
  const requestTag=encode.encode("stq-inspector-request-v1\n");
  const responseTag=encode.encode("stq-inspector-reply-v1\n");
  const join=(...parts)=>{
    const out=new Uint8Array(parts.reduce((n,p)=>n+p.length,0));
    let offset=0;
    for(const p of parts){out.set(p,offset);offset+=p.length}
    return out;
  };
  let grant=null,expired=false;
  function clear(){
    grant?.fill(0);grant=null;
  }
  function pair(hex){
    clear();
    grant=Uint8Array.from(hex.match(/../g),x=>parseInt(x,16));
    expired=false;
  }
  function reset(){
    clear();expired=false;
    document.getElementById("ai-inspector")?.close();
  }
  async function exchange(payload){
    const writing=payload.action!=="inspect";
    if(writing&&(!grant||local||isOld()))throw Error("Approval unavailable. Check pairing and the live runner status.");
    if(!local&&!linkPattern.test(pairing))throw Error("Pair this phone again.");
    const captured=grant;
    const [token,raw]=pairing.split(".");
    const secret=local?null:captured||unhex(raw);
    const path=captured?"pi-review":"inspector";
    const nonce=secret?nacl.randomBytes(24):null;
    const plain=encode.encode(JSON.stringify(payload));
    const body=secret?join(nonce,nacl.secretbox(join(requestTag,plain),nonce,secret)):plain;
    const headers={"X-STQueue":path,"Content-Type":"application/octet-stream"};
    if(!local)headers.Authorization="Bearer "+token;
    let r;
    try{
      r=await fetch("/"+path,{method:"POST",body,headers,cache:"no-store",credentials:"omit",signal:AbortSignal.timeout(7500)});
    }catch{
      throw Error(payload.action==="research"?"Approval unconfirmed. Check history before retrying.":"Cannot reach STQueue. Check the connection.");
    }
    if(captured!==grant)throw Error("The pairing changed.");
    if(r.status===403&&captured){
      clear();expired=true;
      if(!writing)return exchange(payload);
      throw Error(tailnet?"Session ended. Enable Pi again.":"Pi pairing expired or was revoked. Scan a new Pi code.");
    }
    if(!r.ok)throw Error("Inspector unavailable. Check the pairing and collector.");
    if(local)return r.json();
    const packet=new Uint8Array(await r.arrayBuffer());
    const prefix=join(responseTag,nonce);
    const decoded=packet.length>=40&&nacl.secretbox.open(packet.slice(24),packet.slice(0,24),secret);
    if(!decoded||decoded.length<=prefix.length||!nacl.verify(prefix,decoded.slice(0,prefix.length)))throw Error("Unable to verify this reply.");
    const result=JSON.parse(decode.decode(decoded.slice(prefix.length)));
    if(payload.action==="inspect"){
      result.can_approve=!!captured&&result.can_approve===true;
      result.expired=expired;
      if(isOld())result.pi_block="Waiting for fresh runner data";
    }
    return result;
  }
  async function permission(enable){
    if(!tailnet||isOld()||!linkPattern.test(pairing))throw Error("Wait for a live Tailscale connection.");
    const r=await fetch("/tail-pi",{method:"POST",credentials:"omit",cache:"no-store",signal:AbortSignal.timeout(7500),
      headers:{"Content-Type":"application/octet-stream","X-STQueue":"tail-pi",Authorization:"Bearer "+pairing.split(".")[0]},
      body:encode.encode(enable?"enable":"end")});
    if(!r.ok)throw Error("Could not update approval access.");
    const value=await r.text();
    if(enable&&/^[a-f0-9]{64}$/.test(value))pair(value);
    else if(!enable&&value==="ended")clear();
    else throw Error("Could not verify approval access.");
  }
  function attach(parent,f){
    if(!f.ai||!f.id||!f.run_id||!f.attempt||!f.repo)return;
    const b=document.createElement("button");
    b.type="button";b.className="phone-inspect";b.textContent="AI Inspector";
    b.onclick=()=>LocalAI.mobile(f,exchange,tailnet?permission:null);
    parent.append(b);
  }
  return {attach,pair,reset};
})();
