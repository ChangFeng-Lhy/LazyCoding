<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { FitAddon } from '@xterm/addon-fit'
import { Terminal } from '@xterm/xterm'
import GitChanges, { type GitFile } from './components/GitChanges.vue'
import DiffPanel, { type DiffPayload } from './components/DiffPanel.vue'

type Folder = { name: string; path: string }
type Ref = { kind: string; name: string }
type Commit = { hash:string; short:string; subject:string; author:string; date:string; parents:string[]; refs:Ref[] }
type CommitFile = { path:string; oldPath?:string|null; status:string; label?:string; added:string; deleted:string }
type CommitDetail = { hash:string; short:string; subject:string; body:string; author:string; email:string; date:string; parents:string[]; files:CommitFile[] }
type Project = { path: string; name: string; files: GitFile[]; staged: GitFile[]; root: string|null; branch: string|null; hasHead: boolean; gitLoaded: boolean; gitError: string; gitNoRepo: boolean }
type Term = { key: string; label: string; id?: number; terminal?: Terminal; fit?: FitAddon; socket?: WebSocket; status: 'idle'|'connecting'|'connected'|'ended'; host?: HTMLDivElement; observer?: ResizeObserver }
type GraphCommit = { commit: Commit; lane: number; lanes: Array<{from: number; to: number; color: number; merge: boolean}>; color: number; passThrough: number[] }
type Selection = { key: string; file: GitFile; commitHash?: string; commitTitle?: string; commitSubtitle?: string }
const TOKEN_KEY='myserver.pairing-code', PROJECTS_KEY='myserver.projects', DEFAULT_PATH_KEY='myserver.default-folder', REQUIRE_PAIRING=false
const code=ref(sessionStorage.getItem(TOKEN_KEY) ?? '')
const defaultFolder=ref(localStorage.getItem(DEFAULT_PATH_KEY) ?? '')
const savedProjects=JSON.parse(localStorage.getItem(PROJECTS_KEY) ?? '[]') as Array<{path:string;name:string;terms?:Array<{key:string;label:string;id?:number}>}>
const projects=ref<Project[]>(savedProjects.map(({path,name})=>({path,name,files:[],staged:[],root:null,branch:null,hasHead:false,gitLoaded:false,gitError:'',gitNoRepo:false})))
const activePath=ref(projects.value[0]?.path ?? '')
const terms=ref<Record<string,Term[]>>(Object.fromEntries(savedProjects.map(p=>[p.path,(p.terms??[]).map(t=>({...t,status:'idle' as const}))])))
const activeTerm=ref('')
const lastTerms=ref<Record<string,string>>({})
const picker=ref(false), folderPath=ref(''), folders=ref<Folder[]>([]), folderParent=ref<string|null>(null), folderError=ref('')
const settings=ref(false), settingsPath=ref(''), settingsFolders=ref<Folder[]>([]), settingsParent=ref<string|null>(null), settingsError=ref('')
const gitView=ref<'changes'|'timeline'>('changes')
const mainView=ref<'terminal'|'diff'>('terminal')
const timeline=ref<Commit[]>([])
const graph=computed<GraphCommit[]>(()=>buildGraph(timeline.value))
const expandedCommit=ref(''), commitDetail=ref<CommitDetail|null>(null), commitLoading=ref(false), commitError=ref('')
const selection=ref<Selection|null>(null)
const diffData=ref<DiffPayload|null>(null)
const diffLoading=ref(false), diffError=ref('')
let diffRequest=0
const gitFiles=computed(()=>projects.value.find(p=>p.path===activePath.value)?.files ?? [])
const stagedFiles=computed(()=>projects.value.find(p=>p.path===activePath.value)?.staged ?? [])
const activeGitProject=computed(()=>projects.value.find(p=>p.path===activePath.value))
const gitLoading=ref(false)
const currentTerms=computed(()=>terms.value[activePath.value] ?? [])
const activeProject=computed(()=>projects.value.find(p=>p.path===activePath.value))
const selectedTerm=computed(()=>currentTerms.value.find(t=>t.key===activeTerm.value))
const connected=computed(()=>selectedTerm.value?.status==='connected')
let refreshTimer: number|undefined
function api(path:string){return fetch(path,{headers:{'x-pairing-code':code.value}})}
function save(){localStorage.setItem(PROJECTS_KEY,JSON.stringify(projects.value.map(({path,name})=>({path,name,terms:(terms.value[path]??[]).map(t=>({key:t.key,label:t.label,id:t.id}))}))))}
async function refreshGit(project:Project, showLoading=false){
  if(showLoading || !project.gitLoaded)gitLoading.value=true
  try{
    const r=await api(`/api/git?path=${encodeURIComponent(project.path)}`)
    if(!r.ok){
      const body=await r.json().catch(()=>null)
      throw new Error(body?.error ?? `HTTP ${r.status}`)
    }
    const d=await r.json()
    project.files=d.changes ?? []
    project.staged=d.staged ?? []
    project.root=d.root ?? null
    project.branch=d.branch ?? null
    project.hasHead=!!d.hasHead
    project.gitNoRepo=d.isRepo===false
    project.gitError=''
    project.gitLoaded=true
    if(activePath.value===project.path){
      await refreshTimeline(project)
      await reconcileSelection()
    }
  }catch(e){
    project.gitError=(e as Error).message||'无法读取 Git 状态'
    project.gitLoaded=true
  }finally{
    if(activePath.value===project.path)gitLoading.value=false
  }
}
async function reconcileSelection(){
  const project=activeGitProject.value
  if(!project)return
  const current=selection.value
  if(mainView.value==='diff'&&current&&!current.commitHash){
    const exists=[...project.staged,...project.files].find(f=>selectionKey(f)===current.key)
    if(!exists){
      // 保留 diff 标签但提示文件已从变更列表消失，不用空白冒充内容。
      diffData.value=null
      diffLoading.value=false
      diffError.value='该文件已不在当前变更列表中（可能已提交、还原或移出仓库）'
    }else{
      await loadWorktreeDiff(exists)
    }
  }
}
async function browse(path=''){if(REQUIRE_PAIRING&&!code.value){folderError.value='请先输入服务配对码';return}try{const url=path?`/api/folders?path=${encodeURIComponent(path)}`:'/api/folders';const r=await api(url);if(!r.ok)throw new Error('无法读取此目录');const d=await r.json();folderPath.value=d.path;folderParent.value=d.parent;folders.value=d.entries;folderError.value=''}catch(e){folderError.value=(e as Error).message}}
async function browseSettings(path=''){try{const url=path?`/api/folders?path=${encodeURIComponent(path)}`:'/api/folders';const r=await api(url);if(!r.ok)throw new Error('无法读取此目录');const d=await r.json();settingsPath.value=d.path;settingsParent.value=d.parent;settingsFolders.value=d.entries;settingsError.value=''}catch(e){settingsError.value=(e as Error).message}}
async function openPicker(){picker.value=true;await browse(defaultFolder.value)}
async function openSettings(){settings.value=true;settingsPath.value=defaultFolder.value||'';await browseSettings(defaultFolder.value)}
function saveDefaultFolder(path:string){defaultFolder.value=path;if(path)localStorage.setItem(DEFAULT_PATH_KEY,path);else localStorage.removeItem(DEFAULT_PATH_KEY);settings.value=false}
function pickDefaultHere(){if(settingsPath.value)saveDefaultFolder(settingsPath.value)}
async function refreshTimeline(project:Project){try{const r=await api(`/api/timeline?path=${encodeURIComponent(project.path)}`);if(r.ok)timeline.value=(await r.json()).commits??[]}catch{timeline.value=[]}}
async function toggleCommit(commit:Commit){if(expandedCommit.value===commit.hash){expandedCommit.value='';commitDetail.value=null;return}expandedCommit.value=commit.hash;commitDetail.value=null;commitError.value='';if(!activeProject.value)return;commitLoading.value=true;try{const r=await api(`/api/commit?path=${encodeURIComponent(activeProject.value.path)}&hash=${commit.hash}`);if(!r.ok)throw new Error('无法读取提交详情');commitDetail.value=await r.json()}catch(e){commitError.value=(e as Error).message}finally{commitLoading.value=false}}
function selectionKey(file:GitFile){return `${file.staged?'staged':'change'}:${file.path}`}
function findSelectionByDirection(direction:'prev'|'next'){
  const project=activeGitProject.value
  if(!project)return null
  const all=[...project.staged.map(f=>({...f,staged:true})),...project.files.map(f=>({...f,staged:false}))]
  if(!all.length)return null
  const current=all.findIndex(f=>selectionKey(f)===selection.value?.key)
  if(current<0)return all[direction==='next'?0:all.length-1]!
  const next=(current+(direction==='next'?1:-1)+all.length)%all.length
  return all[next]!
}
function navigateChange(direction:'prev'|'next'){
  if(gitView.value!=='changes'&&mainView.value!=='diff'){gitView.value='changes'}
  const next=findSelectionByDirection(direction)
  if(next)selectWorktreeFile(next)
}
async function loadWorktreeDiff(file:GitFile){
  const project=activeGitProject.value
  if(!project)return
  const request=++diffRequest
  diffLoading.value=true
  diffError.value=''
  diffData.value=null
  mainView.value='diff'
  try{
    const scope=file.staged?'staged':'unstaged'
    const params=new URLSearchParams({path:project.path,file:file.path,scope})
    if(file.origPath)params.set('oldPath',file.origPath)
    const r=await api(`/api/git/diff?${params.toString()}`)
    const body=await r.json().catch(()=>null)
    if(request!==diffRequest)return
    if(!r.ok)throw new Error(body?.error ?? `HTTP ${r.status}`)
    diffData.value=body as DiffPayload
  }catch(e){
    if(request!==diffRequest)return
    diffError.value=(e as Error).message||'无法加载差异'
  }finally{
    if(request===diffRequest)diffLoading.value=false
  }
}
async function selectWorktreeFile(file:GitFile){
  const normalized={...file,staged:!!file.staged}
  selection.value={key:selectionKey(normalized),file:normalized}
  await loadWorktreeDiff(normalized)
}
async function selectCommitFile(commit:Commit,file:CommitFile){
  const project=activeGitProject.value
  if(!project)return
  const normalized:GitFile={path:file.path,status:commitStatusToStatus(file.status),label:file.label,code:file.status,staged:false,origPath:file.oldPath??null}
  selection.value={key:`commit:${commit.hash}:${file.path}`,file:normalized,commitHash:commit.hash,commitTitle:`${commit.short} · ${commit.subject}`,commitSubtitle:`${commit.author} · ${commit.date}`}
  const request=++diffRequest
  diffLoading.value=true
  diffError.value=''
  diffData.value=null
  mainView.value='diff'
  try{
    const params=new URLSearchParams({path:project.path,file:file.path,hash:commit.hash})
    if(file.oldPath)params.set('oldPath',file.oldPath)
    const r=await api(`/api/commit/file?${params.toString()}`)
    const body=await r.json().catch(()=>null)
    if(request!==diffRequest)return
    if(!r.ok)throw new Error(body?.error ?? `HTTP ${r.status}`)
    diffData.value=body as DiffPayload
  }catch(e){
    if(request!==diffRequest)return
    diffError.value=(e as Error).message||'无法加载提交文件差异'
  }finally{
    if(request===diffRequest)diffLoading.value=false
  }
}
function commitStatusToStatus(status:string){
  switch(status.charAt(0)){
    case 'A': return 'added'
    case 'D': return 'deleted'
    case 'R': case 'C': return 'renamed'
    default: return 'modified'
  }
}
function retryDiff(){
  if(!selection.value)return
  if(selection.value.commitHash){
    const commit=timeline.value.find(c=>c.hash===selection.value!.commitHash)
    const detail=commitDetail.value
    const file=detail?.files.find(f=>f.path===selection.value!.file.path)
    if(commit&&file)selectCommitFile(commit,file)
  }else selectWorktreeFile(selection.value.file)
}
function closeDiff(){mainView.value='terminal'}
function buildGraph(commits:Commit[]):GraphCommit[]{
  const lanes:Array<{hash:string;color:number}|null>=[]
  const result:GraphCommit[]=[]
  let color=0
  const nextColor=()=>color++%5
  for(const commit of commits){
    let lane=lanes.findIndex(item=>item?.hash===commit.hash)
    if(lane===-1){lane=lanes.length;lanes.push({hash:commit.hash,color:nextColor()})}
    const own=lanes[lane]!
    const passThrough:number[]=[]
    lanes.forEach((item,index)=>{if(item&&index!==lane)passThrough.push(index)})
    const parents=commit.parents
    const edges:Array<{from:number;to:number;color:number;merge:boolean}>=[]
    if(!parents.length){
      lanes[lane]=null
    } else {
      for(let i=0;i<parents.length;i++){
        const parent=parents[i]!
        const existing=lanes.findIndex((item,index)=>item?.hash===parent)
        if(existing!==-1&&existing!==lane){
          edges.push({from:lane,to:existing,color:own.color,merge:true})
        } else if(existing===-1){
          if(i===0){lanes[lane]={hash:parent,color:own.color};edges.push({from:lane,to:lane,color:own.color,merge:false})}
          else{const target=lanes.length;lanes.push({hash:parent,color:nextColor()});edges.push({from:lane,to:target,color:lanes[target]!.color,merge:true})}
        }
      }
    }
    for(let i=0;i<lanes.length;i++){if(lanes[i]&&lanes[i]!.hash===commit.hash&&i!==lane)lanes[i]=null}
    while(lanes.length&&!lanes[lanes.length-1])lanes.pop()
    result.push({commit,lane,lanes:edges,color:own.color,passThrough})
  }
  return result
}
function addProject(){if(projects.value.some(p=>p.path===folderPath.value)){activePath.value=folderPath.value;picker.value=false;return}const p={path:folderPath.value,name:folderPath.value.split('/').filter(Boolean).slice(-1)[0]??'项目',files:[],staged:[],root:null,branch:null,hasHead:false,gitLoaded:false,gitError:'',gitNoRepo:false};projects.value.push(p);terms.value[p.path]=[];activePath.value=p.path;lastTerms.value[p.path]='';picker.value=false;save();refreshGit(p);newTerm()}
function closeProject(path:string){for(const t of terms.value[path]??[])dispose(t,true);projects.value=projects.value.filter(p=>p.path!==path);delete terms.value[path];if(activePath.value===path){activePath.value=projects.value[0]?.path??'';selection.value=null;diffData.value=null;mainView.value='terminal'}save()}
function termKey(){return `${Date.now()}-${Math.random().toString(16).slice(2,7)}`}
async function newTerm(){if(!activeProject.value)return;const t:Term={key:termKey(),label:`终端 ${(terms.value[activePath.value]?.length??0)+1}`,status:'idle'};terms.value[activePath.value]??=[];terms.value[activePath.value].push(t);activeTerm.value=t.key;save();await nextTick();connect(t)}
async function selectTerm(t:Term){activeTerm.value=t.key;await nextTick();if(t.terminal&&t.host){t.fit?.fit();t.terminal.focus()}else connect(t)}
function connect(t:Term){const cwd=Object.keys(terms.value).find(path=>(terms.value[path]??[]).includes(t));if(t.status==='connecting'||t.status==='connected'||!cwd)return;t.terminal?.reset();t.status='connecting';const ws=new WebSocket(`${location.protocol==='https:'?'wss':'ws'}://${location.host}/ws`);t.socket=ws;ws.binaryType='arraybuffer';ws.onopen=()=>ws.send(JSON.stringify({type:'auth',token:code.value,cwd,sessionId:t.id}));ws.onmessage=async e=>{if(typeof e.data==='string'){const m=JSON.parse(e.data);if(m.type==='ready'){t.id=m.sessionId;t.status='connected';save();try{sessionStorage.setItem(TOKEN_KEY,code.value)}catch{};await nextTick();mountTerminal(t)}else if(m.type==='ended'||m.type==='exited'){t.status='ended';dispose(t,false)}else if(m.type==='error'){if(t.id!==undefined){t.id=undefined;t.status='idle';ws.close();setTimeout(()=>connect(t),0)}else{t.status='ended';alert(m.message??'连接失败')}}else if(m.type==='auth_failed'){t.status='ended';alert('配对码不正确，请检查服务启动时显示的配对码。')}}else if(t.terminal)t.terminal.write(new Uint8Array(e.data))};ws.onclose=()=>{if(t.status==='connected')t.status='idle'}}
function mountTerminal(t:Term){if(!t.host||t.terminal)return;const term=new Terminal({cursorBlink:true,fontSize:14,lineHeight:1.35,scrollback:5000,fontFamily:'"JetBrainsMono Nerd Font Mono", "JetBrainsMono Nerd Font", "JetBrains Mono", "Cascadia Code", monospace',theme:{background:'#101519',foreground:'#e7ebe7',cursor:'#e2ad4f',selectionBackground:'#40505a'}});const fit=new FitAddon();term.loadAddon(fit);term.open(t.host);term.onData(data=>send(t,{type:'input',data}));term.onResize(({cols,rows})=>send(t,{type:'resize',cols,rows}));t.terminal=term;t.fit=fit;t.observer=new ResizeObserver(()=>fit.fit());t.observer.observe(t.host);fit.fit();send(t,{type:'resize',cols:term.cols,rows:term.rows});term.focus()}
function send(t:Term,data:object){if(t.socket?.readyState===WebSocket.OPEN)t.socket.send(JSON.stringify(data))}
function dispose(t:Term,end:boolean){if(end)send(t,{type:'end'});t.observer?.disconnect();t.terminal?.dispose();t.terminal=undefined;t.fit=undefined;t.socket?.close();t.socket=undefined}
function endTerm(t:Term){dispose(t,true);t.status='ended';const arr=terms.value[activePath.value]??[];terms.value[activePath.value]=arr.filter(x=>x!==t);if(activeTerm.value===t.key)activeTerm.value=arr.find(x=>x!==t)?.key??''}
function pauseTerm(t:Term|undefined){if(t?.socket){t.socket.onclose=null;t.socket.close();t.socket=undefined;if(t.status==='connected')t.status='idle'}}
watch(activePath,async(path,previous)=>{
  pauseTerm((terms.value[previous]??[]).find(t=>t.key===lastTerms.value[previous]));
  activeTerm.value=lastTerms.value[path]??(terms.value[path]??[])[0]?.key??'';
  selection.value=null;diffData.value=null;diffError.value='';mainView.value='terminal';timeline.value=[];expandedCommit.value='';commitDetail.value=null
  if(activeGitProject.value&&!activeGitProject.value.gitLoaded)refreshGit(activeGitProject.value)
  await nextTick();const t=selectedTerm.value;if(t){if(t.status==='idle')connect(t);else t.fit?.fit()}
})
watch(activeTerm,async(key,previous)=>{if(activePath.value&&key)lastTerms.value[activePath.value]=key;pauseTerm((terms.value[activePath.value]??[]).find(t=>t.key===previous));await nextTick();const t=selectedTerm.value;if(t){if(t.status==='idle')connect(t);t.fit?.fit()}})
function onKeydown(event:KeyboardEvent){
  if(!event.altKey||event.ctrlKey||event.metaKey)return
  if(event.key==='ArrowUp'){event.preventDefault();navigateChange('prev')}
  else if(event.key==='ArrowDown'){event.preventDefault();navigateChange('next')}
  else if(event.key==='ArrowLeft'&&mainView.value==='diff'){event.preventDefault();closeDiff()}
}
onBeforeUnmount(()=>{clearInterval(refreshTimer);window.removeEventListener('keydown',onKeydown);save();for(const list of Object.values(terms.value))for(const t of list)dispose(t,false)})
for(const project of projects.value)refreshGit(project)
if(activePath.value){const restored=terms.value[activePath.value]??[];if(restored.length)activeTerm.value=restored[0].key;else terms.value[activePath.value]=[]}
onMounted(()=>{window.addEventListener('keydown',onKeydown);if(selectedTerm.value)connect(selectedTerm.value)})
refreshTimer=window.setInterval(()=>{if(activeProject.value)refreshGit(activeProject.value)},8000)
function relativeDate(value:string){const time=Date.parse(value);if(!Number.isFinite(time))return value;const seconds=Math.max(0,Math.floor((Date.now()-time)/1000));if(seconds<60)return '刚刚';if(seconds<3600)return `${Math.floor(seconds/60)} 分钟前`;if(seconds<86400)return `${Math.floor(seconds/3600)} 小时前`;if(seconds<604800)return `${Math.floor(seconds/86400)} 天前`;return new Date(time).toLocaleDateString('zh-CN',{month:'short',day:'numeric'})}
function glyph(status:string){return status==='added'||status==='untracked'?'A':status==='deleted'?'D':status==='renamed'?'R':status==='conflicted'?'!':'M'}
function commitFileGlyph(status:string){return status.charAt(0)==='A'?'A':status.charAt(0)==='D'?'D':status.charAt(0)==='R'?'R':status.charAt(0)==='C'?'C':'M'}
</script>

<template>
  <main class="app-shell">
    <header class="topbar"><div class="brand"><span class="brand-mark">⌘</span><span>本机工作台</span></div><div class="project-tabs"><button v-for="p in projects" :key="p.path" class="project-tab" :class="{active:activePath===p.path}" @click="activePath=p.path"><span class="folder-icon">▰</span>{{p.name}}<span class="tab-close" @click.stop="closeProject(p.path)">×</span></button><button class="open-button" @click="openPicker"><b>＋</b> 打开文件夹</button></div><div class="local-state"><i></i>仅本机</div><button class="settings-button" title="设置" @click="openSettings">⚙</button></header>
    <section v-if="activeProject" class="workspace" :class="{hasDiff:mainView==='diff'}"><aside class="git-pane"><div class="pane-heading"><span>源代码管理</span><span class="count">{{gitFiles.length+stagedFiles.length}}</span><button class="timeline-toggle" :class="{chosen:gitView==='timeline'}" title="Git 时间线" @click="gitView=gitView==='timeline'?'changes':'timeline';refreshTimeline(activeProject!)">◷</button><button title="刷新 Git 状态" @click="refreshGit(activeProject!, true)">↻</button></div><div class="repo-name"><span class="branch-icon">⑂</span><span>{{activeGitProject?.branch || activeProject.name}}</span><small v-if="gitLoading" class="sync-dot"></small></div><GitChanges v-if="gitView==='changes'" :changes="gitFiles" :staged="stagedFiles" :selected-key="selection?.key ?? ''" :loading="gitLoading" :error="activeGitProject?.gitError ?? ''" :no-repo="!!activeGitProject?.gitNoRepo" @select="selectWorktreeFile" @navigate="navigateChange" @refresh="refreshGit(activeProject!, true)" /><div v-else class="timeline-list"><div v-if="!timeline.length" class="timeline-empty">暂无提交记录</div><template v-for="row in graph" :key="row.commit.hash"><article class="commit-row" :class="{expanded:expandedCommit===row.commit.hash}" @click="toggleCommit(row.commit)"><span class="commit-graph" :style="{width:`${Math.max(row.lane+1,row.passThrough.length?Math.max(...row.passThrough)+1:1)*14}px`}"><i v-for="p in row.passThrough" :key="'p'+p" class="graph-line" :class="'c'+p" :style="{left:`${p*14+6}px`}"></i><i v-for="(edge,ei) in row.lanes" :key="'e'+ei" class="graph-line" :class="['c'+edge.color,edge.merge?'merge':'']" :style="{left:`${edge.from*14+6}px`,width:`${Math.abs(edge.to-edge.from)*14}px`,transform:edge.to<edge.from?'translateX(-100%)':undefined}"></i><i class="graph-node" :class="'c'+row.color" :style="{left:`${row.lane*14+1}px`}"></i></span><div class="commit-body"><strong :title="row.commit.subject">{{row.commit.subject}}</strong><div class="commit-meta"><code>{{row.commit.short}}</code><span>{{row.commit.author}}</span><span v-for="ref in row.commit.refs" :key="ref.kind+ref.name" class="commit-ref" :class="ref.kind">{{ref.kind==='tag'?'⚑':'⎇'}} {{ref.name}}</span></div><time>{{relativeDate(row.commit.date)}}</time></div></article><div v-if="expandedCommit===row.commit.hash" class="commit-detail"><div v-if="commitLoading" class="commit-detail-note">正在加载提交详情…</div><div v-else-if="commitError" class="commit-detail-note error">{{commitError}}</div><template v-else-if="commitDetail"><div class="commit-detail-meta"><span>{{commitDetail.author}} &lt;{{commitDetail.email}}&gt;</span><span>{{commitDetail.date}}</span></div><p v-if="commitDetail.body" class="commit-detail-body">{{commitDetail.body}}</p><div class="commit-detail-summary">{{commitDetail.files.length}} 个文件变更</div><div class="commit-files"><button v-for="file in commitDetail.files" :key="file.path" class="commit-file-row" :class="{selected:selection?.commitHash===commitDetail.hash&&selection?.file.path===file.path}" :title="file.oldPath?`${file.oldPath} → ${file.path}`:file.path" @click.stop="selectCommitFile(row.commit,file)"><span class="file-glyph" :class="commitStatusToStatus(file.status)">{{commitFileGlyph(file.status)}}</span><span class="commit-file-name" :title="file.path">{{file.path}}</span><small class="added">+{{file.added}}</small><small class="deleted">-{{file.deleted}}</small></button></div></template></div></template></div><div class="git-foot">{{gitView==='timeline'?`${timeline.length} 条最近提交`:'每 8 秒同步一次'}}</div></aside>
      <section class="main-pane"><div class="main-tabs"><button class="main-tab" :class="{active:mainView==='terminal'}" @click="mainView='terminal'"><span>›_</span> 终端</button><button v-if="selection" class="main-tab diff-tab" :class="{active:mainView==='diff'}" @click="mainView='diff'"><span>↔</span><span class="main-tab-name" :title="selection.file.path">{{selection.file.path}}</span><i class="tab-x" @click.stop="closeDiff()">×</i></button></div>
        <div class="terminal-pane" v-show="mainView==='terminal'"><div class="terminal-toolbar"><div class="crumb"><span>{{activeProject.name}}</span><span class="slash">/</span><span class="path-text">{{activeProject.path}}</span></div><div class="terminal-actions"><span class="connection" :class="{online:connected}"><i></i>{{connected?'已连接':'未连接'}}</span><button v-if="selectedTerm" class="end-action" @click="endTerm(selectedTerm!)">结束终端</button></div></div><div class="terminal-hosts"><div v-for="t in Object.values(terms).flat()" :key="t.key" :ref="el=>t.host=el as HTMLDivElement" class="terminal-host" :class="{visible:activePath===Object.keys(terms).find(path=>(terms[path]??[]).includes(t)) && activeTerm===t.key}"></div><div v-if="!currentTerms.length" class="terminal-empty"><span class="prompt">›_</span><h2>从终端开始</h2><p>在 <code>{{activeProject.path}}</code> 中运行 Codex、Git 或其他本机命令。</p><button @click="newTerm">＋ 新建终端</button></div></div><div class="terminal-status"><span><i></i>{{selectedTerm?.status==='connected'?'PTY 已就绪':selectedTerm?.status==='connecting'?'正在连接…':'等待终端'}}</span><span>{{selectedTerm?.label??'无活动终端'}}</span></div></div>
        <DiffPanel v-show="mainView==='diff'" :diff="diffData" :loading="diffLoading" :error="diffError" :title="selection?.commitHash ? selection.file.path : selection?.file.path" :subtitle="selection?.commitHash ? `${selection.commitTitle} · ${selection.commitSubtitle}` : selection?.file.origPath ? `${selection.file.origPath} → ${selection.file.path}` : undefined" @back="closeDiff" @retry="retryDiff" />
      </section>
      <aside class="term-pane"><div class="pane-heading"><span>终端</span><button class="add-term" title="新建终端" @click="newTerm">＋</button></div><div class="term-list"><button v-for="(t,index) in currentTerms" :key="t.key" class="term-item" :class="{selected:activeTerm===t.key}" @click="selectTerm(t)"><span class="terminal-icon">›_</span><span class="term-copy"><strong>{{t.label}}</strong><small>{{t.status==='connected'?'运行中':t.status==='connecting'?'正在连接':'已结束'}}</small></span><i :class="t.status"></i><span class="term-number">{{String(index+1).padStart(2,'0')}}</span></button></div><button class="new-term-row" @click="newTerm"><span>＋</span> 新建终端</button><div class="term-note"><span class="note-dot"></span>每个终端独立运行<br><span class="note-indent">切换项目不会结束进程</span></div></aside>
    </section>
    <section v-else class="no-project"><div class="welcome-mark">⌘</div><h1>先打开一个文件夹</h1><p>选择本机项目目录。终端将在该目录中启动，Git 变更也会显示在工作区。</p><button class="primary" @click="openPicker">打开文件夹</button><div class="home-hint">可浏览 <code>$HOME</code> 及其子目录</div><template v-if="REQUIRE_PAIRING"><label class="home-code-label" for="home-code">服务配对码</label><input id="home-code" v-model="code" class="home-code" type="password" placeholder="粘贴服务启动时显示的配对码"></template></section>
    <div v-if="picker" class="modal-backdrop" @click.self="picker=false"><section class="folder-modal"><header><div><h2>打开文件夹</h2><p>选择一个本机项目目录</p></div><button class="modal-close" @click="picker=false">×</button></header><div v-if="REQUIRE_PAIRING&&!code" class="pairing-row"><label for="pairing-code">服务配对码</label><input id="pairing-code" v-model="code" type="password" placeholder="粘贴 Rust 服务启动时显示的配对码" @change="browse()"></div><div class="folder-path"><span>⌂</span><code>{{folderPath||'$HOME'}}</code><button v-if="folderParent" @click="browse(folderParent)">↑ 上级</button></div><div class="folder-list"><button v-for="f in folders" :key="f.path" class="folder-entry" :class="{selected:folderPath===f.path}" @dblclick="browse(f.path)" @click="folderPath=f.path"><span>▰</span>{{f.name}}<b>›</b></button><div v-if="!folders.length" class="folder-empty">此目录没有可浏览的子文件夹</div></div><p v-if="folderError" class="folder-error">{{folderError}}</p><footer><span>仅限 $HOME 内的目录</span><button class="primary" :disabled="!folderPath" @click="addProject">打开此文件夹</button></footer></section></div>
    <div v-if="settings" class="modal-backdrop" @click.self="settings=false"><section class="folder-modal"><header><div><h2>设置</h2><p>默认打开的文件夹</p></div><button class="modal-close" @click="settings=false">×</button></header><div class="folder-path"><span>⌂</span><code>{{settingsPath||'$HOME'}}</code><button v-if="settingsParent" @click="browseSettings(settingsParent)">↑ 上级</button></div><div class="folder-list"><button v-for="f in settingsFolders" :key="f.path" class="folder-entry" :class="{selected:settingsPath===f.path}" @dblclick="browseSettings(f.path)" @click="settingsPath=f.path"><span>▰</span>{{f.name}}<b>›</b></button><div v-if="!settingsFolders.length" class="folder-empty">此目录没有可浏览的子文件夹</div></div><p v-if="settingsError" class="folder-error">{{settingsError}}</p><footer><button class="link-button" @click="saveDefaultFolder('')">恢复为 $HOME</button><span class="settings-hint">{{defaultFolder?'当前默认：'+defaultFolder:'未设置，使用 $HOME'}}</span><button class="primary" :disabled="!settingsPath" @click="pickDefaultHere">设为默认文件夹</button></footer></section></div>
    <footer class="app-foot"><span><i></i>本地 PTY · WebSocket</span><span>命令在你的机器上运行</span></footer>
  </main>
</template>
