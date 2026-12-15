'use strict';

const $=id=>document.getElementById(id);
const esc=text=>String(text??'').replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
let report=null,local=[],seq=0,attention=false;
const label=t=>(t.pr?'#'+t.pr+' ':'')+t.branch;
const short=sha=>sha?.slice(0,8)||'unknown';
function assessment(t){
  if(t.assignment&&Date.now()/1000-t.assignment.at>86400)return ['warn','Check in','The last manual check-in is over 24 hours old. Contact the owner before taking over.'];
  const c=t.checkout||{};
  if(c.prunable||!t.tracking)return ['bad','Check location','Git could not verify this checkout. Inspect the folder and registration.'];
  if(c.locked)return ['warn','Locked','Check with the owner before changing this checkout.'];
  if(c.detached)return ['warn','Detached HEAD','Identify the owner and preserve the commit before switching branches.'];
  if(c.pr_state==='conflicting')return ['bad','Resolve with owner','GitHub reports a merge conflict with the base branch. Check the PR diff and coordinate with its owner.'];
  if(c.pr_state==='blocked')return ['warn','Check requirements','GitHub is blocking integration. Check required statuses and pending reviews on the PR.'];
  if(t.uncommitted)return ['warn','Review local edits','Check the edited paths with their owner before changing branches.'];
  if(['head differs','head changed'].includes(c.pr_state))return ['warn','Check PR head','The open PR points to another revision. Check which checkout is current.'];
  if(c.pr_state==='merged')return ['info','Review cleanup','This exact commit was merged. Check for ignored files and confirm ownership before removing anything.'];
  if(c.pr_state==='closed')return ['warn','Preserve work','The linked PR closed without merging. Check whether its changes are still needed.'];
  if(c.behind==null||!c.base_sha)return ['warn','Check base','Local base comparison is unavailable. Verify the remote tracking ref.'];
  if(c.pr_state==='base'&&c.behind)return ['warn',c.ahead?'Review divergence':'Sync when idle','The primary checkout trails its cached remote branch. Coordinate before updating it.'];
  if(c.pr_state==='base')return c.ahead?['warn','Review local commits','The base branch has commits outside its remote tracking ref.']:['ok','Current','The checkout matches the cached tracking ref.'];
  if(c.pr_state==='no matching PR')return ['warn','Check ownership','No matching PR found for this revision. Confirm whether this branch is still active.'];
  if(c.pr_state==='draft')return ['info','In development','This draft has a matching local head. Check reviews and CI before integration.'];
  if(c.pr_state==='open')return ['ok','Track PR','No Git merge conflict reported. Check CI and the contract trace before integration.'];
  return ['warn','Verify status','A matching PR or its current merge status could not be confirmed.'];
}
const link=(url,text)=>'<a href="'+esc(url)+'" target="_blank" rel="noreferrer">'+esc(text)+' ↗</a>';
function related(t){
  return report.flags.filter(f=>f.left===label(t)||f.right===label(t));
}
const pretty={'base':'Base branch','head differs':'Other revision','no matching PR':'No match','conflicting':'Merge conflict'};
function row(t,i,max){
  const c=t.checkout||{},[color,action,note]=assessment(t),refs=related(t);
  const pr=c.number||t.pr, tag=(pr?'#'+pr+'  ':'')+(pretty[c.pr_state]||c.pr_state||'unknown');
  const git='https://github.com/'+report.repo;
  const checked=t.tracking? t.uncommitted?t.uncommitted+' edits':'Clean':'Unknown';
  const id='branch'+i, width=Math.min(110,Math.round((c.behind||0)*110/max));
  const diff=c.behind==null?'Unknown':'<span class="behind">'+c.behind+' ↓</span><span class="ruler">'+'▰'.repeat(Math.round(width/11))+'</span><span class="ahead">'+c.ahead+' ↑</span>';
  const suggestions=refs.length?'<a href="/conflicts#'+esc(new URLSearchParams({repo:report.repo,branch:t.branch}).toString())+'">'+refs.length+' connections ↗</a>':'';
  return '<article class="tree '+color+'"><button class="grid treeRow" data-i="'+i+'" aria-controls="'+id+'" aria-expanded="false">'+
   '<span class="branchname"><strong>'+esc(t.branch)+'</strong><small>'+esc(short(t.sha))+' · '+esc(Activity.source(t).join(' / '))+(c.locked?' · locked':'')+'</small></span>'+
   '<span class="'+(checked==='Clean'?'clean':'dirty')+'">'+checked+'</span>'+
   '<span class="counts" title="Commits on base only / commits on this branch only">'+diff+'</span>'+
   '<span class="prtag">'+esc(tag)+'</span><span class="nextstep">'+esc(action)+'</span></button>'+
   '<div class="detail" id="'+id+'" hidden><p>'+esc(note)+'</p><p class="dir">'+esc(t.worktree)+'</p><p class="tracking">'+esc(t.tracking||'Local status unavailable')+'</p><div class="links">'+
   '<button data-copy="'+i+'">Copy path</button>'+(pr?link(git+'/pull/'+Number(pr),'PR #'+pr):'')+
   (/^[a-f0-9]{40}$/.test(t.sha)?link(git+'/commit/'+t.sha,'Commit'):'')+suggestions+'</div>'+toolsFor(t,i)+'</div></article>';
}
function render(){
  const query=$('find').value.trim().toLowerCase();
  const opened=new Set([...document.querySelectorAll('.treeRow[aria-expanded=true]')].map(x=>x.dataset.i));
  const max=Math.max(1,...local.map(t=>t.checkout?.behind||0));
  const rows=local.map((t,i)=>{
    const c=t.checkout||{};
    if(attention&&!['warn','bad'].includes(assessment(t)[0]))return '';
    const text=[t.branch,Activity.source(t)[0],t.assignment?.intent,t.sha,t.worktree,c.pr_state,c.number?'#'+c.number:'',assessment(t)[1]].join(' ').toLowerCase();
    if(query&&!text.includes(query))return '';
    return row(t,i,max);
  });
  $('rows').innerHTML=rows.join('')||'<p class="empty">'+(local.length?'No matching worktrees':'No local checkout was found. Check the configured repository and its folder.')+'</p>';
  for(const button of $('rows').querySelectorAll('.treeRow')){
    const t=local[Number(button.dataset.i)],checkout=t.checkout;
    const pr=t.pr||(["open","blocked","conflicting","draft"].includes(checkout?.pr_state)&&checkout.number);
    const draft=prDraft({...t,repo:report.repo,pr});
    if(draft)button.nextElementSibling.querySelector(".links").append(PrHandoff.button(draft));
    if(opened.has(button.dataset.i))toggle(button);
  }
}
function toggle(button){
 const expand=button.getAttribute('aria-expanded')==='false';
 button.setAttribute('aria-expanded',expand);$(button.getAttribute('aria-controls')).hidden=!expand;
}
function message(msg){$('banner').textContent=msg;$('banner').hidden=!msg}
async function copy(text,b){
 try{await navigator.clipboard.writeText(text);const old=b.textContent;b.textContent='Copied';setTimeout(()=>b.textContent=old,1600)}
 catch{message('Clipboard unavailable. Select the path in the expanded row.')}
}
$('rows').onclick=e=>{
 const b=e.target.closest('.treeRow');if(b)toggle(b);
 const cp=e.target.closest('[data-copy]');if(cp)copy(local[Number(cp.dataset.copy)].worktree,cp);
 const act=e.target.closest('[data-action]');if(act)manage(act.dataset.action,local[Number(act.dataset.index)]);
};
$('copy').onclick=()=>{
 if(!report)return;
 const lines=['STQueue · local worktrees · '+report.repo+' · '+new Date(report.checked*1000).toISOString(),
  'Read-only observations. Check refs and ownership before acting.',...report.warnings];
 for(const t of local){
  const c=t.checkout||{};
  lines.push(t.branch+' @ '+t.sha+' · '+(t.tracking?t.uncommitted+' edits':'unknown')+' · '+(c.number?'#'+c.number+' ':'')+(c.pr_state||'unknown')+' · '+(c.behind??'?')+' behind '+(c.base||'base')+' · '+assessment(t)[1]);
  if(t.assignment)lines.push(t.assignment.agent+' · '+t.assignment.intent+' · '+t.assignment.paths.join(', ')+' · checked in '+Activity.age(t.assignment.at));
 }
 for(const f of report.flags.filter(f=>f.level!=='overlap').slice(0,10))lines.push(f.level+' · '+f.left+' ↔ '+f.right+' · '+f.why+' '+f.next);
 copy(lines.join('\n'),$('copy'));
};
$('find').oninput=render;
$('attention').onclick=()=>{attention=!attention;$('attention').setAttribute('aria-pressed',attention);render()};
async function data(path){const r=await fetch(path,{cache:'no-store'});if(!r.ok)throw Error('Local collector unavailable');return r.json()}
function show(r){
  report=r;local=r.tasks.filter(t=>t.worktree);
  const peers=r.tasks.filter(t=>t.pr&&!t.worktree);
  const base=local.find(t=>t.checkout?.base_sha)?.checkout;
  const issues=local.filter(t=>['warn','bad'].includes(assessment(t)[0])).length;
  const clean=local.filter(t=>t.tracking&&!t.uncommitted).length;
  $('stamp').textContent='Checked '+new Date(r.checked*1000).toLocaleTimeString();
  $('base').textContent=base?'Base  '+base.base+'  /  '+short(base.base_sha):'Local checkouts';
  $('hint').textContent='Cached ref';
  $('copy').disabled=false;
  $('create').disabled=!base?.base_sha;
  Activity.map($('graph'),r);
  Activity.refresh($('trails'),r,r.tasks.map(t=>t.signal).filter(Boolean),false);
  $('counters').innerHTML='<span><b>'+local.length+'</b> local</span><span><b>'+clean+'</b> clean</span><span class="review"><b>'+issues+'</b> need attention</span>';
  $('trace').href='/conflicts#'+new URLSearchParams({repo:r.repo});
  const notices=[...r.warnings];if(Date.now()/1000-r.checked>420)notices.unshift('Scan is over seven minutes old.');
  message(notices.join(' · '));render();
  $('remoteCount').textContent=peers.length;
  $('peers').innerHTML=peers.map(t=>{
    const hits=related(t),risks=hits.filter(f=>f.level!=='overlap').length;
    return '<div class="peer">'+link('https://github.com/'+r.repo+'/pull/'+Number(t.pr),'#'+t.pr)+'<span>'+esc(t.name)+'</span>'+
    (hits.length?'<a class="'+(risks?'dirty':'')+'" href="/conflicts#'+esc(new URLSearchParams({repo:r.repo,branch:t.branch}).toString())+'">'+(risks?risks+' review':hits.length+' shared')+' ↗</a>':'<small>—</small>')+'</div>'
  }).join('')||'<p class="empty">No additional open PRs in this scan</p>';
  $('peers').querySelectorAll(".peer").forEach((row,i)=>{
    const draft=prDraft({...peers[i],repo:r.repo});
    if(draft)row.append(PrHandoff.button(draft));
  });
}
async function load(){
 const id=++seq;
 try{
  if(!$('repo').options.length){
    const info=await data('/api/conflicts');
    if(!info.repos?.length)throw Error('No configured repositories.');
    $('repo').replaceChildren(...info.repos.map(r=>new Option(r,r)));
  }
  const repo=$('repo').value;
  const [r,b]=await Promise.all([data('/api/worktrees/'+repo),data('/api/status').catch(()=>null)]);
  if(id!==seq)return;
  if(!r||r.repo!==repo){message('Collecting worktrees for '+repo+'…');return}
  Activity.jobs(r,b);show(r);
  if(window.Lens)$("gitTools").replaceChildren(Lens.tools(Math.max(0,b?.repos.indexOf(repo)??$("repo").selectedIndex)));
  $('roster').textContent='Agents & access'+(b?.agent_counts?' · '+b.agent_counts.total:'')+' →';
 }catch(e){message(e.message);$('stamp').textContent='Unavailable'}
}
$('repo').onchange=()=>{report=null;local=[];$('find').value='';$('copy').disabled=true;
 $('create').disabled=true;$('graph').replaceChildren();$('trails').replaceChildren();$('actionStatus').hidden=true;
 for(const k of ['peers','rows','counters','hint','base','remoteCount'])$(k).replaceChildren();
 load()};
async function postAction(data){
 const response=await fetch('/api/worktree-actions',{method:'POST',headers:{'Content-Type':'application/json','X-STQueue':'worktree-actions'},body:JSON.stringify(data)});
 const result=await response.json();
 if(!response.ok||result.error)throw Error(result.error||'Review unavailable.');
 return result
}
$('reload').onclick=async()=>{
 const previous=report?.checked||0;
 $('reload').disabled=true;$('reload').textContent='Scanning…';
 try{
   await postAction({action:'rescan'});
   for(let i=0;i<45;i++){
      await new Promise(resolve=>setTimeout(resolve,2000));await load();
      if(report?.checked>previous)return
   }
   message('Still scanning. The latest snapshot will appear automatically.')
 }catch(e){message(e.message)}
 finally{$('reload').disabled=false;$('reload').textContent='↻ Rescan'}
};
setInterval(()=>{if(!document.hidden&&!$('manage').open&&!document.activeElement.closest('#graph'))load()},15000);
let reading=false;
async function pollAgent(){
  if(reading||!report||document.hidden)return;
  const current=report;reading=true;
  try{
    const rows=await data('/api/agent-activity');
    if(report===current)Activity.refresh($('trails'),current,rows,false);
  }catch{if(report===current)$('trails').textContent='Agent feed unavailable. Reconnecting…'}
  finally{reading=false}
}
setInterval(pollAgent,2500);
document.addEventListener('visibilitychange',pollAgent);


const actions={create:'New worktree',assign:'Assign work',renew:'Check in',handoff:'Edit or hand off',release:'Release',remove:'Remove checkout'};
function toolsFor(t,i){
 const a=t.assignment,c=t.checkout||{};
 const button=k=>'<button data-action="'+k+'" data-index="'+i+'" class="'+(k==='remove'?'danger':'')+'">'+actions[k]+'</button>';
 if(c.locked||c.prunable||c.detached||!t.tracking)return '';
 const details=a?'<p class="claim">'+esc(a.agent)+' · '+esc(a.intent)+' · '+Activity.age(a.at)+'</p><p class="tracking">'+esc(a.paths.join('  ·  '))+'</p>':'';
 const controls=a?button('renew')+button('handoff')+button('release'):button('assign')+(c.pr_state==='merged'&&!t.uncommitted?button('remove'):'');
 return details+'<div class="links">'+controls+'</div>'
}
let operation,review;
function manage(action,t){
 const c=local.find(t=>t.checkout?.base_sha)?.checkout;
 if(!report||(!t&&!c))return;
 operation={action,repo:report.repo,branch:t?.branch,sha:t?.sha||c.base_sha,previous:t?.assignment?.at};review=null;
 $('manager').reset();$('error').textContent='';
 $('operation').textContent=actions[action];
 $('target').textContent=report.repo+' · '+(t?.branch||c.base)+' @ '+short(operation.sha);
 $('branch').value='codex/';$('newName').hidden=action!=='create';
 $('agent').value=t?.assignment?.agent||'';$('intent').value=t?.assignment?.intent||'';
 $('paths').value=t?.assignment?.paths.join('\n')||'';
 $('assignment').hidden=!['assign','handoff'].includes(action);
 $('inputs').hidden=false;$('confirmation').hidden=true;
 $('apply').textContent='Review';$('manage').showModal();
}
$('create').onclick=()=>manage('create');
$('cancel').onclick=()=>$('manage').close();
$('manage').oncancel=e=>{if($('apply').disabled)e.preventDefault()};
$('manager').onsubmit=async e=>{
 e.preventDefault();if($('apply').disabled)return;
 if(review&&$('confirm').value!==review.word){$('error').textContent='Type the exact confirmation above.';return}
 $('error').textContent='';$('apply').disabled=$('cancel').disabled=true;
 try{
   const data=review?{ticket:review.ticket,confirm:$('confirm').value}:{...operation,
       branch:operation.branch||$('branch').value.trim(),agent:$('agent').value.trim(),intent:$('intent').value.trim(),paths:$('paths').value.trim()};
   const result=await postAction(data);
   if(!review){
     review=result;$('inputs').hidden=true;$('confirmation').hidden=false;
     const paths=data.paths.split('\n').map(s=>s.trim().replace(/\/$/,'')).filter(Boolean);
     const overlaps=report.tasks.filter(t=>t.branch!==data.branch&&t.paths.some(p=>paths.some(x=>p===x||p.startsWith(x+'/')||x.startsWith(p+'/'))));
     $('plan').textContent=result.message+(overlaps.length?' · Planned paths also touched by '+overlaps.map(label).join(', ')+'. Check ownership before editing.':'');
     $('word').textContent=result.word;$('apply').textContent='Confirm';$('confirm').focus();return
   }
   $('manage').close();
   $('actionStatus').hidden=false;
   $('actionStatus').classList.toggle('attention',!!result.warning);
   $('actionStatus').textContent=(result.warning||'Completed · '+actions[result.action]+' · '+result.branch+(result.action==='create'?' · '+result.path:''))+' · Refreshing scan…';
   const previous=report.checked,repo=report.repo;
   let attempts=0;
   async function poll(){
     if($('repo').value!==repo)return;
     await load();
     if(report?.checked>previous||++attempts>=30){$('actionStatus').textContent=$('actionStatus').textContent.replace('Refreshing scan…',report?.checked>previous?'Scan updated':'Waiting for next scan');return}
     setTimeout(poll,2000)
   }
   setTimeout(poll,1500);
 }catch(err){$('error').textContent=err.message;if(review){review=null;$('inputs').hidden=false;$('confirmation').hidden=true;$('confirm').value='';$('apply').textContent='Review'}}
 finally{$('apply').disabled=$('cancel').disabled=false}
};
load();
