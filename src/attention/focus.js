"use strict";
// Shared read-only presentation for the loopback dashboard and paired viewer.
// A group is a navigation aid. Every underlying alert retains its own links and snooze.
window.Focus=(()=>{
  const now=()=>Math.floor(Date.now()/1000);
  const n=(count,name)=>count+" "+name+(count===1?"":"s");
  const join=(...xs)=>xs.filter(Boolean).join(" · ");
  const age=t=>{
    const s=Math.max(0,now()-t);
    return t?(s<60?"just now":s<3600?Math.floor(s/60)+"m ago":s<86400?Math.floor(s/3600)+"h ago":Math.floor(s/86400)+"d ago"):"";
  };
  const dur=s=>s==null?"—":s>=3600?Math.floor(s/3600)+"h "+Math.floor(s/60)%60+"m":
    String(Math.floor(s/60)).padStart(2,"0")+":"+String(Math.floor(s%60)).padStart(2,"0");
  function el(tag,cls,...kids){
    const e=document.createElement(tag);
    if(cls)e.className=cls;
    for(const x of kids)if(x!=null&&x!==false)e.append(x);
    return e;
  }
  const div=(cls,...kids)=>el("div",cls,...kids);
  const mono=text=>el("span","fq-mono",text);
  function button(cls,action,...parts){
    const b=el("button",cls,...parts);
    b.type="button";b.onclick=action;return b;
  }
  const paths={
    ok:"M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M8 12l3 3 5-6",
    disk:"M3 14 7 5h10l4 9M3 14h18v5H3zM6 16.5h.1m3 0h.1",
    failure:"M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M9 9l6 6m0-6-6 6",
    access:"M12 2 4 5v6c0 5 4 9 8 11 4-2 8-6 8-11V5zM12 7v6m0 3h.01",
    merge:"M8.5 5a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0M8.5 19a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0M20.5 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0M6 7.5v9M6 8q0 4 6 4t6 2.5",
    go:"M9 5l7 7-7 7", info:"M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M12 8h.01M12 11v5"
  };
  function icon(name){
    const svg=document.createElementNS("http://www.w3.org/2000/svg","svg");
    const path=document.createElementNS(svg.namespaceURI,"path");
    svg.setAttribute("viewBox","0 0 24 24");svg.setAttribute("class","fq-icon fq-"+name);
    svg.setAttribute("aria-hidden","true");path.setAttribute("d",paths[name]);svg.append(path);return svg;
  }
  const jobs=i=>i.jobs||i.runs?.flatMap(r=>r.jobs)||[];
  const hosted=j=>!j.self_hosted&&/^GitHub Actions [0-9]+$/.test(j.runner||"");
  const testOf=i=>jobs(i).find(j=>j.lead?.test)?.lead.test||"";
  const bucket=i=>{
    if(i.kind!=="recovery"||i.source!=="GitHub Actions"||i.runs)return "";
    const js=jobs(i);
    if(js.length&&js.every(j=>j.diagnosis==="Disk space exhausted"&&j.confidence==="High")){
      if(js.every(hosted))return "disk-hosted";
      if(js.every(j=>j.self_hosted))return "disk-self";
      return "disk-unknown";
    }
    return "failure";
  };
  function rank(i){
    if(i.intent==="approval")return 0;
    if(i.intent==="action"||i.intent==="input"||i.intent==="reported")return 1;
    if(i.source==="Host"||i.source==="Runner")return 2;
    if(i.kind==="decision")return 3;
    if(i.kind==="blocked")return 6;
    return bucket(i)==="failure"?5:4;
  }
  const ref=i=>i.pr?"#"+i.pr:i.runner_display||i.runner||i.branch||"";
  function describe(g){
    const {rows,type}=g,first=rows[0],disk=type.startsWith("disk-");
    const many=rows.length>1;
    const prs=new Set(rows.map(i=>i.pr).filter(Boolean));
    const time=Math.max(...rows.map(i=>i.since||0));
    g.priority=rank(first);
    g.icon=first.kind==="decision"?"access":first.kind==="blocked"?"merge":disk||first.source==="Host"?"disk":"failure";
    g.tone=first.kind==="recovery"?"red":"gold";
    g.title=first.title;
    g.subtitle=join(ref(first),first.workflow||first.source);
    g.label=first.intent==="approval"?"Approval waiting":first.intent==="reported"?"Approval reported":
      first.intent==="input"?"Input requested":first.intent==="action"?"GitHub action required":
      first.kind==="decision"?"Review first":first.kind==="blocked"?"Blocked":"Investigate";
    if(disk){
      const task=rows.every(i=>jobs(i).length===1&&jobs(i)[0].name===jobs(first)[0].name)?jobs(first)[0].name:"";
      g.title=rows.length+" "+(task?task+" ":"")+(many?"runs":"run")+" reported disk space errors";
      g.subtitle=join(type==="disk-hosted"?"GitHub-hosted":type==="disk-self"?"Self-hosted":"Runner storage",
        many?(prs.size?n(prs.size,"PR"):""):ref(first),age(time));
    }else if(g.test){
      g.title=g.test.split("::").pop();
      const checks=[...new Set(rows.flatMap(jobs).map(j=>j.name).filter(Boolean))];
      g.subtitle=join(many&&prs.size?n(prs.size,"PR"):ref(first),checks.length===1&&checks[0],age(time));
    }else if(first.source==="GitHub"&&first.title==="Merge requirements pending"){
      g.title=(first.pr?"PR #"+first.pr:"Merge")+" blocked";
      g.subtitle="GitHub hasn’t identified the missing requirement";
    }else if(first.source==="Agent access"&&first.intent==="review"&&first.title.startsWith("Review access · ")){
      g.title="Review access for "+first.title.slice("Review access · ".length);
      g.subtitle="Check the scope of this agent’s permissions";
    }
    const attempts=rows.flatMap(i=>i.runs||[i]);
    const owners=attempts.map(i=>i.investigation?.owner?.agent).filter(Boolean);
    if(owners.length){
      const who=new Set(owners).size===1?owners[0]:n(new Set(owners).size,"agent");
      const amount=attempts.length>1?owners.length+"/"+attempts.length+" claimed":"Investigating";
      g.subtitle=join(amount,who,g.subtitle);
      g.label=join(amount,who);
    }
    return g;
  }
  function groups(items){
    const map=new Map();
    for(const item of items){
      const type=bucket(item);
      // Unrelated failures stay apart. Only runs that name the same test share an entry.
      const test=type==="failure"?testOf(item):"";
      const key=JSON.stringify([item.repo||"",type,type.startsWith("disk-")?"":test||item.id]);
      if(!map.has(key))map.set(key,{key,type,test,rows:[]});
      map.get(key).rows.push(item);
    }
    return [...map.values()].map(describe).sort((a,b)=>a.priority-b.priority);
  }
  function groupButton(g,open,multi){
    const first=g.rows[0];
    const title=el("b","",g.title);
    const b=button("fq-item fq-"+g.tone,()=>open(first.id),icon(g.icon),
      el("span","",title,el("small","",join(multi&&first.repo,g.subtitle))),icon("go"));
    b.dataset.key=first.id;
    return b;
  }
  function groupDetail(g,pick){
    const hostedDisk=g.type==="disk-hosted",disk=g.type.startsWith("disk-");
    const heading=disk?"Same error across runs":"Failed runs";
    const summary=hostedDisk?"These jobs reported insufficient space on GitHub-hosted runners. Freeing space on this PC won’t change their capacity.":
      disk?"The jobs reported insufficient space. Check the job volume and temporary storage on each runner.":
      "These runs name the same failed test. Fix it once, then rerun each PR.";
    const panel=el("section","na-detail fq-group",
      div("fq-kicker",g.rows[0].repo),el("h2","",g.title),el("p","fq-explain",summary));
    const diagram=disk&&g.rows.length<=6&&g.rows.every(r=>r.pr)&&new Set(g.rows.map(r=>r.pr)).size===g.rows.length;
    if(diagram){
      const refs=div("fq-refs");
      for(const r of [...g.rows].sort((a,b)=>a.pr-b.pr)){
        const who=r.investigation?.owner?.agent;
        const b=button("",()=>pick(r.id),"#"+r.pr+(who?" · "+who:""));
        b.setAttribute("aria-label","Inspect PR #"+r.pr+" · "+r.title+(who?" · "+who:""));
        b.dataset.key="member-"+r.id;
        refs.append(b);
      }
      panel.append(refs,div("fq-cause",icon("failure"),"Disk space error"));
    }
    if(!diagram)panel.append(el("h3","",heading));
    if(!diagram)for(const row of g.rows){
      const b=button("fq-member",()=>pick(row.id),
        el("span","",join(ref(row),row.title),el("small","",join(row.investigation?.owner?.agent,row.workflow,age(row.since)))),icon("go"));
      b.dataset.key="member-"+row.id;panel.append(b);
    }
    if(disk)panel.append(div("na-next",el("h3","","Where to start"),
      el("p","","Compare the first failed write in two logs. Check whether both jobs filled the same volume before retrying.")));
    return panel;
  }
  function queue(s,repo){
    const match=v=>!repo||v.repo===repo;
    // GitHub numbers runners separately in each repository.
    const runners=[...new Map(s.runners.filter(match).map(r=>[r.repo+"/"+(r.id||r.name),r])).values()];
    const active=[...new Map([...(s.running||[]),...s.runners.flatMap(r=>r.job?[r.job]:[])]
      .filter(match).map(j=>[j.repo+"/"+j.id,j])).values()];
    const totals=Object.entries(s.job_totals||{}).filter(([key])=>!repo||repo===key);
    const sum=k=>totals.reduce((v,[,row])=>v+(row[k]||0),0);
    const waiting=s.waiting.filter(match);
    return {runners,active,waiting,running:Math.max(active.length,sum("running")),
      queued:Math.max(waiting.length,sum("waiting"),repo?0:s.current.waiting||0)};
  }
  // Older collectors send aliases only on the runner inventory. Never borrow a
  // display name from a different repository or a replacement registration.
  function runnerLabel(j,runners){
    if(j.runner_display)return j.runner_display;
    if(!j.runner)return j.pool||"";
    const matches=(runners||[]).filter(r=>j.repo&&r.repo===j.repo&&r.name===j.runner&&
      (j.runner_id==null||r.id===j.runner_id));
    return matches.length===1&&matches[0].display||j.runner;
  }
  function runCard(j,open,stale,runners){
    const wait=j.status!=="in_progress",late=j.progress==="late";
    const status=stale?"Last seen":wait?"Waiting":late?"Over estimate":"Running";
    const label=runnerLabel(j,runners),runner=mono(label);
    if(j.runner&&j.runner!==label)runner.title="GitHub · "+j.runner;
    const head=div("fq-line",el("span","fq-kicker",status),runner);
    const b=button("fq-run"+(wait||late||stale?" fq-warn":""),()=>open(j),head,
      el("b","",join(j.workflow,j.job)),mono(join(j.repo,j.pr&&"#"+j.pr,j.branch,j.sha?.slice(0,8))));
    b.dataset.key="job-"+j.repo+"/"+j.id;
    if(wait)b.append(div("fq-time",dur(j.wait_s)+" waiting"));
    else{
      const p=el("progress");p.max=100;p.value=j.percent||0;p.setAttribute("aria-label","Estimated progress");
      const eta=!j.eta||j.eta==="-"||stale?"":j.eta+(j.eta.startsWith("+")?" over":" left");
      b.append(p,div("fq-line",mono(stale?"":j.progress),mono(join(dur(j.duration_s)+" elapsed",eta))));
    }
    return b;
  }
  function live(q,s,opt,stale){
    const busy=q.runners.filter(r=>r.online&&r.busy).length;
    const offline=q.runners.filter(r=>!r.online).length;
    const box=div("fq-activity",div("fq-line",el("h3","","Runner capacity"),
      mono(join(busy+" busy",(q.runners.length-busy-offline)+" idle",offline&&offline+" offline"))));
    const pools=new Map();
    for(const r of q.runners){
      const os=/^windows$/i.test(r.os)?"Windows":/^linux$/i.test(r.os)?"Linux":r.os||"Other";
      if(!pools.has(os))pools.set(os,[]);
      pools.get(os).push(r);
    }
    for(const [os,rs] of pools){
      const bar=div("fq-slots");
      const working=rs.filter(r=>r.online&&r.busy).length;
      const down=rs.filter(r=>!r.online).length;
      for(const r of rs.slice(0,80)){
        const slot=el("i",!r.online?"off":r.busy?"on":"");slot.title=r.display||r.name;bar.append(slot);
      }
      box.append(div("fq-pool",mono(os),bar,mono(join(working+" / "+rs.length,down&&down+" offline"))));
    }
    if(!pools.size)box.append(el("p","fq-explain","No registered runners in this view."));
    for(const [rows,total,label] of [[q.active,q.running,"running"],[q.waiting,q.queued,"waiting"]]){
      if(!total)continue;
      if(label==="waiting")box.append(el("h3","fq-waiting",total+" waiting"));
      for(const job of rows)box.append(runCard(job,opt.job,stale,s.runners));
      if(total>rows.length)box.append(el("p","fq-explain","Showing "+rows.length+" of "+total+" "+label+" jobs."));
    }
    if(!q.running&&!q.queued)box.append(div("fq-empty",stale?"Waiting for fresh data":busy?"Matching jobs to runners…":"No active jobs"));
    const m=s.current,percent=v=>v==null?"—":v+"%";
    const machine=div("fq-machine",div("fq-line",el("h3","","This PC"),mono(m.disk_free_gib==null?"":m.disk_free_gib+" GiB free")));
    const grid=div("fq-metrics");
    for(const [name,v] of [["CPU",m.cpu_pct],["RAM",m.ram_used_pct],["Disk active",m.disk_busy_pct]])
      grid.append(div("",mono(name),el("b","",percent(v))));
    machine.append(grid);
    if(opt.manage)machine.append(button("fq-action",opt.manage,"Manage runners",icon("go")));
    box.append(machine);
    return box;
  }
  // Scope counts to the same repository as the rows. Never treat a permission review as a pause.
  function pausedCount(s,repo){
    const visible=(s.attention?.items||[]).filter(i=>i.intent==="approval"&&(!repo||!i.repo||i.repo===repo)).length;
    return Math.max(visible,repo?0:s.agent_counts?.paused||0);
  }
  function mount(target,s,opt){
    const d=s.attention,repo=opt.repo||"";
    const stale=!!(opt.offline||!d||d.stale||s.current.stale||s.error||!s.github_at||now()-s.current.time>30);
    const q=queue(s,repo),multi=!repo&&s.repos.length>1;
    const open=Attention.openItems(d,repo);
    const rows=groups(open),counts=Attention.count(d,repo);
    const raw=(d?.items||[]).filter(i=>!repo||!i.repo||repo===i.repo);
    const approvals=pausedCount(s,repo);
    const notes=Attention.notesFor(d,repo);
    const incomplete=notes.some(v=>/agent alerts/i.test(v))||!s.agent_counts;
    const reported=raw.some(i=>i.intent==="reported");
    const active=opt.live;
    const root=div("fq-shell");
    const summary=stale?"Status unconfirmed":approvals?n(approvals,"agent approval")+" waiting":
      reported?"Approval reported · verify":rows.length?n(rows.length,"item")+(rows.length===1?" needs":" need")+" a look":incomplete?"Partial agent coverage":"No agent approvals waiting";
    const title=active?(stale?"Last known activity":q.running+" "+(q.running===1?"job":"jobs")+" running"):summary;
    const ok=!stale&&!approvals&&!reported&&!incomplete&&!rows.length;
    const head=div("fq-top",el("h2",ok?"":"fq-gold",!active&&icon(ok?"ok":"info"),title));
    if(active)head.append(mono(stale?"Status unconfirmed":q.queued?q.queued+" queued":"Queue clear"));
    else{
      const slots=div("fq-slots");
      for(const r of q.runners.slice(0,12))slots.append(el("i",!r.online?"off":r.busy?"on":""));
      head.append(button("fq-jump",opt.board,slots,join(q.running+" running",q.queued+" queued"),icon("go")));
    }
    root.append(head);
    const section=div("fq-list");
    if(active) {
      section.append(div("fq-kicker","Needs a look"));
      root.append(div("fq-live",live(q,s,opt,stale),section));
    }else{
      const lead=rows[0]?.priority<=3?rows.shift():null;
      if(lead){
        const item=lead.rows[0];
        const action=item.intent==="approval"?"Inspect request":item.source==="Agent access"?"Review access":"View details";
        const text=item.intent==="review"&&item.evidence?.includes("Drive root writable")&&item.evidence.includes("Machine-wide reads")?
          "The policy allows reads across this PC and writes at the drive root.":item.evidence||item.next;
        const review=button("fq-primary",()=>opt.open(item.id,true),action,icon("go"));
        review.dataset.key=item.id;
        root.append(div("fq-hero fq-"+lead.tone,icon(lead.icon),
          div("",div("fq-kicker",join(lead.label,multi&&item.repo,item.pr&&"#"+item.pr)),el("h3","",lead.title),el("p","",text)),
          review));
      }
      if(rows.length)section.append(div("fq-line",el("h3","",rows.every(g=>g.priority>=4&&g.rows[0].source!=="PR description")?"Builds & merges":"Also worth checking"),mono(n(rows.length,"group"))));
      if(rows.length||!lead)root.append(section);
    }
    for(const group of rows.slice(0,6))section.append(groupButton(group,opt.open,multi));
    if(!rows.length&&section.parentNode)section.append(div("fq-empty",stale||notes.length?"No items in this snapshot":counts.later?"No unsnoozed items":"No open issues"));
    if(rows.length>6||counts.later)root.append(button("fq-action",()=>opt.open(""),join(rows.length>6?"View all groups":"Open inbox",counts.later&&counts.later+" snoozed"),icon("go")));
    if(active)section.append(div("fq-caption",summary));
    for(const note of notes)root.append(div("fq-note",icon("info"),note));
    for(const b of root.querySelectorAll("button:not([data-key])"))b.dataset.key=b.className;
    const focus=target.contains(document.activeElement)?document.activeElement.dataset.key:"";
    root.dataset.repo=repo;
    if(!active&&target.firstElementChild?.isEqualNode(root))return;
    target.replaceChildren(root);
    if(focus)for(const b of root.querySelectorAll("[data-key]"))if(b.dataset.key===focus)b.focus({preventScroll:true});
  }
  return {groups,groupButton,groupDetail,mount,queue,pausedCount,runnerLabel};
})();
