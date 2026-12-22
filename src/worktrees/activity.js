'use strict';
// One diagram for both displays. Only use text nodes for repository content.
window.Activity=(()=>{
 const states=new Map();
 const key=t=>(t.pr?'#'+t.pr+' ':'')+t.branch;
 const isLocal=t=>!!(t.local||t.worktree);
 function jobs(r,b){
   // A subsequent push must not inherit an earlier revision's running checks.
   const active=b?.current&&!b.current.stale&&Date.now()/1000-b.current.time<=35
    ?[...(b.runners||[]).map(x=>x.job).filter(Boolean),...(b.waiting||[])]:[];
   for(const t of r.tasks){
     t.signal=connection(b?.agent_activity,r,t);
     t.reporters=b?.registry?.agents?.filter(a=>a.repo===r.repo&&a.health==='fresh'&&a.state!=='idle'&&a.branch===t.branch&&(!a.pr||!t.pr||a.pr===t.pr))||[];
     t.ci=active.filter(j=>j.repo===r.repo&&j.branch===t.branch&&j.sha===(t.rev||t.sha)&&(!j.pr||!t.pr||j.pr===t.pr));
   }
 }
 const age=ts=>{const s=Math.max(0,Date.now()/1000-ts);return !ts?'unknown':s<60?'now':s<3600?Math.floor(s/60)+'m ago':s<86400?Math.floor(s/3600)+'h ago':Math.floor(s/86400)+'d ago'};
 function source(t){
   const agent=t.assignment?.agent||t.agent;
   if(agent)return [agent,'assigned'];
   if(t.reporters?.length===1)return [t.reporters[0].id,'reported'];
   if(t.reporters?.length>1)return [t.reporters.length+' reporters','reported'];
   if(t.owner)return [t.owner,'declared'];
   const prefix=t.branch.split('/')[0].toLowerCase();
   const hint={codex:'Codex',claude:'Claude',dependabot:'Dependabot'}[prefix];
   return typeof hint==='string'&&t.branch.includes('/')?[hint,'inferred']:['Unassigned','no owner'];
 }
 const status=t=>t.assignment?.at||t.at?((Date.now()/1000-(t.assignment?.at||t.at)>86400)?'Check-in overdue':'Checked in'):'PR / commit';
 const node=(name,cls,text)=>{const n=document.createElement(name);n.className=cls;if(text!=null)n.textContent=text;return n};
 function connection(rows,r,t){
   if(!isLocal(t))return null;
   return rows?.find(a=>a.repo===r.repo&&a.branch===t.branch&&(!t.pr||t.pr===a.pr))||null
 }
 const seconds=at=>Math.max(0,Math.floor(Date.now()/1000-at));
 const since=at=>seconds(at)<60?seconds(at)+'s ago':age(at);
 const when=at=>new Date(at*1000).toLocaleTimeString([],{hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false});
 function phase(a){
   const e=a.events[0];
   if(!a.available||seconds(a.sampled)>20)return ['quiet','Source offline'];
   if(!e)return ['quiet','No task events'];
   if(e.kind==='approval')return ['wait','Approval requested'];
   if(e.kind==='failed')return ['error','Command failed'];
   if(e.kind==='stopped')return ['wait','Stopped'];
   if(e.kind==='done')return ['quiet','Turn complete'];
   if(seconds(e.at)>90)return ['quiet','No recent event'];
   return ['recent',e.kind==='running'?'Started · '+e.label:e.label];
 }
 function timeline(a,owner,compact=false,checkout=null){
   const box=node('section','agentTrail'+(compact?' compact':''));
   const [color,state]=phase(a),e=a.events[0];
   const heading=node('div','trailHead');
   const suffix=' · PR '+a.pr;
   heading.append(node('b','','#'+a.pr+'  /  '+(owner.endsWith(suffix)?owner.slice(0,-suffix.length):owner)),node('small','',a.available&&seconds(a.sampled)<=20?'Feed · '+since(a.sampled):'Last sample · '+since(a.sampled)));
   const focus=node('div','trailFocus '+color);
   focus.append(node('strong','',state),node('small','',e?since(e.at):''));
   box.append(heading,focus);
   const g=a.git, stats=node('div','trailStats');
   if(g){
     stats.append(node('span','',g.sha),node('span','',g.files+' changed'),node('span','',g.staged+' staged'));
     if(g.conflicts)stats.append(node('span','error',g.conflicts+' unmerged locally'));
     if(checkout?.pr_state==='conflicting')stats.append(node('span','error','PR conflicts with base'));
     if(checkout?.pr_state==='blocked')stats.append(node('span','error','PR blocked'));
   }
   else stats.append(node('span','','Checkout status unavailable'));
   box.append(stats);
   const entries=node('div','trailEvents');
   for(const ev of a.events.slice(0,compact?3:8)){
     const row=node('div','trailRow '+ev.kind);
     const outcome={finished:'Finished',running:'Started',failed:'Failed',approval:'Check Codex',stopped:'Stopped'}[ev.kind];
     row.append(node('time','',when(ev.at)),node('span','',ev.label),node('b','',outcome||''));
     entries.append(row)
   }
   box.append(entries);
   if(e?.kind==='approval')box.append(node('small','trailInfo','Last reported by Codex at '+when(e.at)+'. Open the agent thread to check the request.'));
   else if(!compact)box.append(node('small','trailInfo','Recorded tool events and Git status. A quiet period can include planning or waiting.'));
   return box
 }
 function refresh(host,r,rows,compact){
   host.replaceChildren();
   for(const t of r.tasks){
     t.signal=connection(rows,r,t);
     if(t.signal)host.append(timeline(t.signal,source(t)[0],compact,t.checkout))
   }
 }
 function button(cls,tip,go){
   const b=node('button',cls);b.type='button';b.title=tip;b.onclick=go;return b
 }
 function svg(h){
   const s=document.createElementNS('http://www.w3.org/2000/svg','svg');
   s.setAttribute('viewBox','0 0 100 '+h);s.setAttribute('preserveAspectRatio','none');s.setAttribute('aria-hidden','true');s.classList.add('cables');return s;
 }
 function wire(s,d,cls){
   const p=document.createElementNS(s.namespaceURI,'path');p.setAttribute('d',d);p.setAttribute('class',cls);s.append(p)
 }
 function map(host,r,choose){
   const state=states.get(r.repo)||{};states.set(r.repo,state);
   const visible=r.tasks.filter(t=>t.pr||t.assignment||t.agent||t.edits||t.uncommitted||!['base','merged','closed'].includes(t.checkout?.pr_state));
   visible.sort((a,b)=>Number(!!b.signal)-Number(!!a.signal)||(b.updated||0)-(a.updated||0));
   if(!visible.length){host.replaceChildren(node('p','empty','No open PRs or active branches in this scan.'));return}
   const agents=[...new Set(visible.map(t=>source(t)[0]))];
   if(!agents.includes(state.agent))state.agent='';
   const links=t=>r.flags.filter(f=>f.left===key(t)||f.right===key(t));
   const first=visible.find(t=>t.signal)||visible.find(t=>links(t).some(f=>f.level!=='overlap'))||visible[0];
   const current=visible.find(t=>key(t)===state.target)||first;
   const peers=links(current).map(f=>f.left===key(current)?f.right:f.left);
   const h=visible.length*50, trunk=svg(h), arcs=svg(h);
   const group=node('div','owners'), lanes=node('div','lanes'), graph=node('div','activityGraph');
   const draw=()=>map(host,r,choose);
   const focus=key(current);
   agents.forEach((a,i)=>{
     const tasks=visible.filter(t=>source(t)[0]===a);
     const b=button('ownerNode','Highlight '+a,()=>{
       state.agent=state.agent===a?'':a;
       if(state.agent)state.target=key(tasks[0]);
       draw();host.querySelectorAll('.ownerNode')[i].focus({preventScroll:true})
     });
     b.setAttribute('aria-pressed',state.agent===a);
     const tags=[...new Set(tasks.map(t=>source(t)[1]))];
     b.append(node('strong','',a),node('small','',tasks.length+' · '+(tags.length===1?tags[0]:'mixed')));
     group.append(b)
   });
   visible.forEach((t,i)=>{
     const id=key(t), [agent,tag]=source(t), hits=links(t);
     const from=h*(agents.indexOf(agent)+.5)/agents.length, to=i*50+25;
     const strong=state.agent?agent===state.agent:id===focus||peers.includes(id);
     const level=hits.some(f=>f.level==='conflict')?'conflict':hits.some(f=>f.level==='review')?'review':hits.length?'overlap':'none';
     wire(trunk,'M0 '+from+' C48 '+from+' 52 '+to+' 100 '+to,strong?'bright':'');
     const b=button('taskNode '+(id===focus?'selected ':'')+(state.agent&&!strong?'faded ':'')+'severity-'+level,
       id+' · '+agent+' ('+tag+')',()=>{
         state.target=id;state.agent='';draw();
         host.querySelectorAll('.taskNode')[i].focus({preventScroll:true});
         if(choose)choose(t,hits)
       });
     const ref=t.pr||t.checkout?.number||t.signal?.pr;
     if(t.signal)b.classList.add('linkedAgent');
     const details=node('span','taskText');
     const live=t.ci?.filter(j=>j.status==='in_progress').length||0;
     const jobState=live?'● '+live+' running':t.ci?.length?t.ci.length+' queued':(isLocal(t)?'PC':'PR')+' · '+age(t.updated);
     details.append(node('strong','',t.assignment?.intent||(t.name==='Local checkout'?t.branch:t.name)),
        node('small',live||t.signal?'ciLive':'',t.signal?'● Linked agent'+(live?' · '+live+' jobs':''):jobState+(hits.length?' · '+hits.length+' linked':'')));
     b.setAttribute('aria-pressed',id===focus);
     b.append(node('b','taskRef',ref?'#'+ref:'local'),details,node('span','signal',level==='conflict'?'!':level==='review'?'?':hits.length?'◆':'·'));lanes.append(b)
   });
   const pairs=new Set();
   for(const f of r.flags){
     const i=visible.findIndex(t=>key(t)===f.left), j=visible.findIndex(t=>key(t)===f.right);
     const pair=[i,j].sort().join('/');
     if(i<0||j<0||i===j||pairs.has(pair))continue;
     pairs.add(pair);
     const a=i*50+25,b=j*50+25,w=25+Math.min(70,Math.abs(i-j)*12);
     wire(arcs,'M0 '+a+' C'+w+' '+a+' '+w+' '+b+' 0 '+b,'edge-'+f.level+([f.left,f.right].includes(focus)?' active':''))
   }
   graph.append(group,trunk,lanes,arcs);host.replaceChildren(graph);
   if(!choose)inspect(host,r,current,links(current),peer=>{state.target=peer;state.agent='';draw()});
 }
 function inspect(host,r,t,hits,select){
   const detail=node('section','inspectTask');const [who,tag]=source(t);
   detail.append(node('div','mapTag',who+' · '+tag), node('h3','',t.assignment?.intent||(t.name==='Local checkout'?t.branch:t.name)),node('p','mapMeta',key(t)+' · '+t.sha.slice(0,8)),node('p','mapMeta',status(t)+' · '+age(t.assignment?.at||t.updated)+' · '+t.paths.length+' paths'));
   if(!hits.length)detail.append(node('p','mapMeta','No shared paths or contract flags detected for this branch.'));
   const buttons=node('div','mapLinks');
   function link(href,text){const a=node('a','',text);a.href=href;buttons.append(a)}
   if(t.pr)link('https://github.com/'+r.repo+'/pull/'+Number(t.pr),'Open PR ↗');
   if(hits.length)link('/conflicts#'+new URLSearchParams({repo:r.repo,branch:t.branch}),'Trace connections ↗');
   detail.append(buttons);
   for(const j of t.ci||[]){
     const a=node('a','ciJob',(j.runner_display||j.runner||'Waiting')+' · '+j.job+' ↗');
     a.href='https://github.com/'+r.repo+'/actions/runs/'+Number(j.run_id)+'/job/'+Number(j.id);
     detail.append(a)
   }
   for(const f of hits){
      const peer=f.left===key(t)?f.right:f.left;
      const b=button('peerJump severity-'+f.level,peer,()=>select(peer));
      b.append(node('strong','',(f.level==='overlap'?'Shared paths':f.level)+'  ↔  '+peer),node('span','',f.why));
      detail.append(b)
   }
   host.append(detail)
 }
 return {map,age,source,key,status,jobs,timeline,connection,refresh}
})();
