"use strict";
const $=id=>document.getElementById(id), txt=(id,value)=>$(id).textContent=value;
const invoke=(action,payload=null)=>window.__TAURI__.core.invoke('request',{action,payload});
const win=window.__TAURI__.window.getCurrentWindow();
const titles={home:'Inicio',mods:'Mods',storage:'Almacenamiento',activity:'Actividad',settings:'Ajustes',server:'Servidor local'};
const names={auto:'Automático',multimc:'MultiMC',ultimmc:'UltimMC',polymc:'PolyMC',prism:'Prism Launcher',sk:'SKlauncher',official:'Minecraft Launcher',custom:'Personalizado'};
const actions={remove_mod:'Guardando el mod en el respaldo…',status:'Revisando la instancia y el repositorio…',check:'Verificando archivos…',sync:'Sincronizando el pack…',play:'Abriendo el launcher…',create:'Creando instancia…',save:'Guardando ajustes…',login:'Verificando acceso a GitHub…',logout:'Cerrando sesión…',rebuild:'Generando manifiesto…',server:'Preparando el servidor…'};
let savedForm=null,busy=false,page='home',timeout,dialogAction,st=null,menuItems=[],lastChecked=0;
const logs=[],dlg=$('dialog');
function el(tag,cls,value){
 const n=document.createElement(tag);if(cls)n.className=cls;
 if(value!=null)n.textContent=value;return n
}
function time(){return new Date().toLocaleTimeString('es-ES',{hour12:false})}
function log(text,level='info'){
 logs.push({time:time(),text,level});if(logs.length>260)logs.shift();
 if(page==='activity') {drawLogs();document.querySelector('main').scrollTop=1e7}
 if(busy && level==='info')txt('busyLabel',text)
}
function drawLogs(){
 const list=$('logs');list.replaceChildren();
 if(!logs.length)list.append(el('p','empty','No hay actividad en esta sesión.'));
 for(const v of logs){let line=el('div','entry '+v.level);line.append(el('time','',v.time),el('span','',v.text));list.append(line)}
}
function toast(msg,error=false){
 clearTimeout(timeout);txt('toast',msg);$('toast').className=error?'error':'';$('toast').hidden=false;
 timeout=setTimeout(()=>$('toast').hidden=true,error?7800:3400)
}
function tag(id,label,type=''){txt(id,label);$(id).className='tag '+type}
function nav(next){
 if(!st&&next!=='activity'&&next!=='home')return;
 closeMenu();page=next;
 for(const key in titles)$(key).hidden=key!==next;
 for(const b of document.querySelectorAll('nav [data-go]')){b.classList.toggle('active',b.dataset.go===next);b.setAttribute('aria-current',b.dataset.go===next?'page':'false')}
 txt('pageName',titles[next]);document.querySelector('main').scrollTop=0;
 if(next==='mods')drawMods();if(next==='storage')measure();
 if(next==='activity')drawLogs();
 if(next==='settings')settings()
}
function closeMenu(){$('launchMenu').hidden=true;$('arrow').setAttribute('aria-expanded','false')}
function showMenu(){
 const m=$('launchMenu');if(!m.hidden)return closeMenu();
 m.replaceChildren(el('p','','Abrir con'));menuItems=[{kind:'auto',name:'Automático',path:''},...st.known.launchers];
 menuItems.forEach((item,index)=>{
  const n=el('button');n.dataset.act='selectApp';n.dataset.index=index;n.title=item.path||'Elegir según la instancia';
  n.innerHTML=icon('layers');n.append(el('span','',item.name));
  if(item.kind===st.config.kind && (!st.config.executable||item.path===st.config.executable)){
   n.insertAdjacentHTML('beforeend',icon('check'))
  }
  m.append(n)
 });
 const end=el('button');end.dataset.go='settings';end.innerHTML=icon('settings')+'Configurar launchers';m.append(el('hr'),end);m.hidden=false;$('arrow').setAttribute('aria-expanded','true')
}
function draw(){
 const c=st.config;let missing=st.missingClientMods.length,good=st.manifestCount-missing;
 txt('count',st.manifestCount);txt('mc',st.mcVersion);txt('neo',st.neoforge);
 txt('good',good);txt('total','/ '+st.manifestCount);
 $('bar').style.width=(st.manifestCount?100*good/st.manifestCount:0)+'%';
 tag('modState',missing?missing+' por revisar':'Completos',missing?'warn':'ok');
 txt('branch',st.branch||'main');
 tag('gitState',st.checkError?'Sin conexión':st.dirty?'Cambios':st.behind?'Actualización':st.remoteCommit?'Al día':st.githubLoggedIn||st.usingGit?'Sin verificar':'Sin conectar',st.dirty||st.behind||st.checkError?'warn':st.remoteCommit?'ok':'');
 txt('user',st.githubLoggedIn?'@'+st.githubUser:'Conectar GitHub');
 $('account').classList.toggle('connected',st.githubLoggedIn);
 const chosen=st.known.instances.find(i=>i.path===st.instanceDir);
 txt('launcher',st.plan.name||names[c.kind]||'Configurar');
 txt('instanceName',chosen?chosen.name+'  ·  '+(chosen.id||st.mcVersion):(c.root===st.portable?'Instancia portátil':st.instanceDir));
 $('dir').title=st.instanceDir;document.querySelector('.current').title=st.instanceDir;
 $('play').title=st.plan.error||((st.plan.direct?'Iniciar con ':'Abrir ')+st.plan.name);
 tag('srvState',st.hasLocalServer?'Disponible':'Sin configurar',st.hasLocalServer?'ok':'');
 $('startServer').disabled=!st.hasLocalServer;
 txt('srvDesc',st.hasLocalServer?'Hay un script de inicio en la carpeta seleccionada. Comprueba su procedencia antes de ejecutarlo.':'No se encontró un script de inicio en la instancia seleccionada.');
 txt('serverPath',c.root+'\\server_local\\iniciar_servidor.bat');
 if(page==='mods')drawMods();if(page==='settings')settings();
}
function drawMods(){
 const scope=$('filter').value,q=$('search').value.trim().toLowerCase();
 const matched=[...st.mods,...(st.extras||[]).map(file=>({file,extra:true,installed:true}))].filter(m=>m.file.toLowerCase().includes(q) && (scope==='all'||(scope==='extra'&&m.extra)||(scope==='bad'&&!m.installed)||(scope==='ok'&&m.installed)||(scope==='client'&&m.side==='client')));
 txt('modHeading',st.manifestCount+' mods en el pack');
 txt('modSummary',st.clientModsCount+' JAR locales · '+st.missingClientMods.length+' por revisar · '+(st.extras||[]).length+' adicionales · '+matched.length+' visibles');
 const frag=document.createDocumentFragment();
 for(const m of matched){
  const row=el('div','modline');row.innerHTML='<div class="tile">'+icon('box')+'</div>';
  const info=el('div');info.append(el('b','',m.file),el('p','',(m.extra?'Fuera del manifiesto':m.side==='client'?'Solo cliente':'Cliente y servidor')+(m.size?'  ·  '+(m.size/1048576).toLocaleString('es-ES',{maximumFractionDigits:2})+' MB':'')+(m.url?'  ·  Con enlace de descarga':'')));
  if(m.sha1)info.title='SHA-1  '+m.sha1;
  row.append(info,el('span','tag '+(m.installed?'ok':'warn'),m.extra?'Adicional':m.installed?'Instalado':m.mismatch?'Diferente':'Falta'));
  if(m.installed||m.mismatch){
   const remove=el('button','removeMod');
   remove.type='button';remove.title='Quitar '+m.file;remove.setAttribute('aria-label',remove.title);
   remove.innerHTML=icon('trash');
   remove.onclick=()=>{
    if(busy)return;
    const payload={root:st.config.root,instance:st.instanceDir,file:m.file};
    modal('¿Quitar este mod?','trash',m.file+' · Cierra Minecraft antes de continuar. El archivo se moverá a .levelup-respaldo dentro de la instancia.'+(m.extra?'':' Si forma parte del pack, la próxima sincronización podrá reinstalarlo.'),'Quitar mod',()=>run('remove_mod',payload));
    $('confirm').classList.add('removeConfirm');
    $('modalButtons').querySelector('[data-act="dismiss"]').focus();
   };
   row.append(remove)
  }
  frag.append(row)
 }
 if(!matched.length)frag.append(el('p','empty','No hay mods con estos filtros.'));
 $('modList').replaceChildren(frag)
}
function kindHelp(){
 const kind=$('kind').value;
 const n=st.known.launchers.find(l=>l.kind===kind);
 $('exe').placeholder=n?n.path:'Detectar automáticamente';
 txt('kindHelp',kind==='auto'?'Se elige el launcher vinculado a la instancia. También puedes buscar un archivo .exe o .jar.':
 kind==='sk'||kind==='official'?'Recibirá la carpeta de juego. Puede que tengas que elegir el perfil de NeoForge y pulsar Jugar de nuevo.':
 kind==='custom'?'Elige un archivo .exe o .jar y configura los argumentos que admite tu launcher.':
 'Elige una instancia de este launcher. Se usará el nombre de su carpeta como ID.')
}
function settings(){
 const c=st.config;const options=$('instance');options.replaceChildren();
 options.add(new Option('Carpeta elegida manualmente',''));
 options.add(new Option('Instancia portátil junto al launcher',st.portable));
 for(const i of st.known.instances){
  const title=[i.name,i.version,i.loader,names[i.kind]].filter(Boolean).join('  ·  ');
  options.add(new Option(title,i.path))
 }
 options.value=c.root;if(options.selectedIndex===-1)options.value='';
 $('root').value=c.root;$('kind').value=c.kind;$('exe').value=c.executable;$('iid').value=c.instanceId;
 $('args').value=c.args.join('\n');$('exitGame').checked=c.closeOnPlay;$('autoCheck').checked=c.verifyPackOnStart;savedForm=JSON.stringify(readConfig());
 $('command').hidden=true;kindHelp()
}
function readConfig(){
 return {kind:$('kind').value,root:$('root').value.trim(),executable:$('exe').value.trim(),instanceId:$('iid').value.trim(),args:$('args').value.split(/\r?\n/).map(a=>a.trim()).filter(Boolean),closeOnPlay:$('exitGame').checked,verifyPackOnStart:$('autoCheck').checked}
}
function modal(title,ico,description,ok,callback){
 if(dlg.open)dlg.close();
 const box=$('dialogBody');dialogAction=callback;
 box.innerHTML='<div class="row"><div class="tile violet">'+icon(ico)+'</div><h2 id="modalTitle"></h2><button class="end" data-act="dismiss" aria-label="Cerrar diálogo">'+icon('close')+'</button></div><div id="modalText"></div><div class="actions" id="modalButtons"><button class="button" data-act="dismiss">Cancelar</button><button class="button primary" id="confirm" data-act="confirm"></button></div>';
 txt('modalTitle',title);txt('confirm',ok);
 if(description)$('modalText').append(el('p','prose',description));
 dlg.setAttribute('aria-labelledby','modalTitle');dlg.showModal();$('confirm').focus();
}
function extraButton(title,action){
 const btn=el('button','button',title);btn.dataset.act=action;$('modalButtons').prepend(btn)
}
function account(){
 if(st?.githubLoggedIn){
  modal('GitHub','github','Conectado como @'+st.githubUser+'. Al salir se eliminará la sesión cifrada de este equipo.','Cerrar sesión',()=>run('logout'));return
 }
 modal('Conectar GitHub','github','Necesitas una invitación a HadoGG/levelup-plus-rpg y un token con acceso de lectura al contenido del repositorio.','Conectar',()=>{
   const value=$('token').value.trim();$('token').value='';return run('login',value)
 });
 const link=el('button','link');link.dataset.act='tokenPage';link.innerHTML=icon('external')+'Crear token en GitHub';
 const token=el('input');token.id='token';token.type='password';token.autocomplete='off';token.placeholder='Token personal de GitHub';token.maxLength=1024;token.setAttribute('aria-label','Token de GitHub');
 $('modalText').append(link,token,el('p','hint','Se cifra con tu cuenta de Windows y se guarda junto al launcher. Comparte solo el ejecutable o el ZIP original.'));
 token.focus();token.onkeydown=e=>{if(e.key==='Enter')$('confirm').click()}
}
function repo(){
 modal('Repositorio','branch','HadoGG/levelup-plus-rpg','Verificar',()=>run('check'));
 const r=[['Origen',st.usingGit?'Git local · origin':'GitHub'],['Rama',st.branch],['Commit local',st.commit||'Sin registrar'],['Commit remoto',st.remoteCommit||'Sin verificar'],['Pendientes',st.remoteCommit?(st.usingGit?st.behind:st.behind?'Hay una actualización':'Ninguno'):'Sin verificar']];
 if(st.usingGit)r.push(['Commits por subir',st.ahead],['Cambios locales',st.dirty?'Sí':'No']);
 if(lastChecked)r.push(['Última revisión',lastChecked]);
 for(const [label,value] of r){const row=el('div','stat');row.append(el('span','',label),el('b','',value));$('modalText').append(row)}
 if(st.checkError)$('modalText').append(el('p','hint',st.checkError));
 if(!st.githubLoggedIn&&!st.usingGit)extraButton('Conectar GitHub','account');
}
function askSync(){
 if(!st.usingGit&&!st.githubLoggedIn)return account();
 modal('Sincronizar el pack','download','Se actualizarán mods, KubeJS y configuraciones. Si hay mods adicionales o diferentes podrás elegir cuáles conservar antes de aplicar los cambios. Cierra el juego antes de continuar.','Sincronizar',()=>run('sync',{root:st.config.root}));
 $('modalText').append(el('code','path',st.instanceDir),el('p','hint',st.clientModsCount+' archivos .jar en esta carpeta. Comprueba que corresponda al pack.'));
 extraButton('Cambiar carpeta','settings')
}
function play(){
 if(st.plan.error){
  return modal('Configura el launcher','layers',st.plan.error,'Abrir ajustes',()=>nav('settings'))
 }
 if(st.missingClientMods.length||st.behind){
  modal('Revisa la instancia','info',st.missingClientMods.length?'Hay '+st.missingClientMods.length+' mods que faltan o no coinciden. Puedes sincronizar antes de iniciar o continuar con la instalación actual.':'Hay una actualización disponible. Puedes jugar con la versión local o sincronizar primero.','Jugar igualmente',()=>run('play',{root:st.config.root}));
  extraButton('Sincronizar','sync');return
 }
 return run('play',{root:st.config.root})
}
async function run(action,payload=null){
 if(busy)return;
 busy=true;closeMenu();$('toast').hidden=true;
 let timer=setTimeout(()=>{$('busy').hidden=false},230);
 txt('busyLabel',actions[action]||'Preparando…');
 if(actions[action]&&action!=='status')log(actions[action]);
 try{
  let res=await invoke(action,payload);
  if(res?.config){
   st=res;draw();
   if(action==='remove_mod'){lastChecked=0;toast('Mod retirado. Consulta la ruta del respaldo en Actividad.')}
   if(action==='status')log('Instancia activa · '+st.instanceDir);
   if(st.packChecked){
    lastChecked=time();
    log(st.checkError?'Repositorio inaccesible. Verificación local completada.':st.remoteCommit?'Repositorio verificado · '+st.remoteCommit:'Manifiesto local verificado.');
    toast(st.checkError?'No se pudo consultar el repositorio. Se revisaron los archivos locales.':(!st.remoteCommit?'Verificación local completada.':st.behind?'Hay una actualización disponible.':'Verificación completada.')+' '+st.missingClientMods.length+' mods por revisar.',!!st.checkError)
   }
   if(!st.packChecked&&['save','create','login','logout','sync','rebuild','server'].includes(action)){
    lastChecked=0;
    toast({save:'Ajustes guardados.',create:'Instancia creada. Sincroniza para instalar los mods.',login:'Acceso al repositorio verificado.',logout:'Sesión eliminada.',sync:'Sincronización terminada.',rebuild:'Manifiesto actualizado.',server:'Se solicitó el inicio del servidor.'}[action])
   }
  }
  if(action==='play'){
    if(res.close)await win.close();else toast(res.message)
  }
  return res
 }catch(err){
  const message=String(err);log(message,'error');toast(message,true);
  if(action==='status'&&!st){
   txt('instanceName','Revisa la carpeta');txt('launcher','Sin instancia');
   const fallback=await invoke('fallback').catch(()=>null);
   if(fallback){st=fallback;draw();nav('settings')}
  }
 }finally{clearTimeout(timer);$('busy').hidden=true;busy=false}
}
async function act(key,node){
 if(key==='dismiss'){dlg.close();return}
 if(key==='clear'){logs.length=0;drawLogs();return}
 if(key==='copy'){
  try{await navigator.clipboard.writeText(logs.map(v=>v.time+'  '+v.text).join('\n'));toast('Registro copiado.')}catch{toast('No se pudo copiar. Selecciona el texto del registro.',true)}return
 }
 if(busy){return}
 if(key==='tokenPage'){node.disabled=true;try{await invoke('token_page');node.innerHTML=icon('external')+'Volver a abrir GitHub'}catch(e){$('modalText').append(el('p','error',String(e)))}finally{node.disabled=false}return}
 if(key==='confirm'){const fn=dialogAction;dlg.close();return fn?.()}
 if(dlg.open)dlg.close();
 if(!st){if(key==='account')return account();return run('status')}
 switch(key){
  case 'open_mods':return run('open_mods',{root:st.config.root});
  case 'storage':return measure();
  case 'reviewClean':return reviewClean();
  case 'play':return play();
  case 'options':return showMenu();
  case 'settings':return nav('settings');
  case 'check':case 'open':return run(key);
  case 'repo':return repo();
  case 'account':return account();
  case 'sync':return askSync();
  case 'selectApp':{
   const item=menuItems[+node.dataset.index],cfg={...st.config,kind:item.kind,executable:item.path,args:[],instanceId:''};
   if(await run('save',cfg)){if(st.plan.error){nav('settings');toast(st.plan.error,true)}}
   return
  }
  case 'reset':return settings();
  case 'save':return run('save',readConfig());
  case 'pickFolder':case 'pickExe':{
   const file=key==='pickExe',p=await run('pick',{file});
   if(p){$(file?'exe':'root').value=p;if(!file){$('instance').value=p;$('iid').value=''}$('command').hidden=true}return
  }
  case 'preview':{
   const r=await run('preview',readConfig());if(!r)return;
   const p=r.plan;txt('command',p.error||[p.program,...p.args].map(s=>/\s/.test(s)?'"'+s+'"':s).join(' '));$('command').hidden=false;return
  }
  case 'create':return modal('Crear instancia','layers','Se creará LEVEL-UP-RPG para Minecraft 1.21.1 y NeoForge 21.1.268 en el launcher seleccionado. Se guardarán los ajustes y se restablecerán el ID y los argumentos. Las instancias existentes se conservan.','Crear instancia',async()=>{if(await run('create',readConfig()))nav('home')});
  case 'server':return modal('Iniciar servidor','server','Se ejecutará el script de servidor de la carpeta elegida. Continúa solo si conoces su procedencia.','Iniciar servidor',()=>run('server',{root:st.config.root}));
  case 'rebuild':return modal('Regenerar manifiesto','list','Solo para quien desarrolla el pack. Reemplaza el manifiesto local con todos los JAR de esta instancia y consulta sus hashes SHA-1 en Modrinth.','Regenerar',()=>run('rebuild',{root:st.config.root}))
 }
}
document.addEventListener('click',e=>{
 const node=e.target.closest('button');
 if(!e.target.closest('.cta'))closeMenu();
 if(node?.dataset.go)nav(node.dataset.go);
 if(node?.dataset.act)act(node.dataset.act,node)
});
dlg.addEventListener('click',e=>{if(e.target===dlg && (e.clientX<dlg.getBoundingClientRect().left||e.clientX>dlg.getBoundingClientRect().right||e.clientY<dlg.getBoundingClientRect().top||e.clientY>dlg.getBoundingClientRect().bottom))dlg.close()});
dlg.addEventListener('close',()=>{if(!dlg.open){$('dialogBody').replaceChildren();dialogAction=null}});
document.addEventListener('keydown',e=>{if(e.key==='Escape')closeMenu();if(!dlg.open&&e.ctrlKey&&e.key===',')nav('settings')});
$('search').oninput=$('filter').onchange=drawMods;
$('kind').onchange=()=>{$('exe').value='';$('iid').value='';$('args').value='';kindHelp()};
$('instance').onchange=()=>{
 const p=$('instance').value;
 if(!p){$('root').focus();return}
 $('root').value=p;$('iid').value='';
 const inst=st.known.instances.find(i=>i.path===p);
 if(inst&&inst.kind!=='auto'&&$('kind').value!=='auto'&&$('kind').value!==inst.kind){
  $('kind').value=inst.kind;$('kind').onchange()
 }
};
$('root').oninput=()=>{$('instance').value='';$('iid').value=''};
$('settings').oninput=()=>$('command').hidden=true;
$('min').onclick=()=>win.minimize();
$('max').onclick=()=>win.toggleMaximize();
$('close').onclick=()=>win.close();
let resizeTimer;
window.addEventListener('resize',()=>{clearTimeout(resizeTimer);resizeTimer=setTimeout(async()=>{const m=await win.isMaximized();$('max').innerHTML=icon(m?'restore':'max');$('max').title=m?'Restaurar':'Maximizar'},160)});
(async()=>{
 await window.__TAURI__.event.listen('review-mods',({payload})=>reviewMods(payload));
 await window.__TAURI__.event.listen('journal',({payload})=>log(payload.text,payload.level));
 await window.__TAURI__.event.listen('wait-close',()=>toast('Espera a que termine la operación para cerrar.'));
 await window.__TAURI__.core.invoke('ui_ready');
 checkLauncher(false);
 await run('status');

})().catch(e=>toast(String(e),true));

let disk;
function bytes(n){
 const unit=Math.min(4,Math.max(0,Math.floor(Math.log2(n||1)/10)));
 return (n/1024**unit).toLocaleString('es-ES',{maximumFractionDigits:2})+' '+['B','KiB','MiB','GiB','TiB'][unit]
}
function choices(list,clean,finish){
 const d=$('choices');d.replaceChildren();
 const hint=clean?'Elige qué archivos borrar definitivamente. Se omitirán los que hayan cambiado desde la medición.':'Activa los mods que quieres conservar. Si desactivas uno, se guardará un respaldo y se usará la versión del pack si existe. Mantener varias versiones de un mod puede impedir el inicio.';
 const menu=el('div','toolRow'),count=el('span'),rows=el('div','choiceList'),bar=el('div','actions');
 const checks=list.map(v=>{
  const label=el('label','choice'),input=el('input');input.type='checkbox';input.checked=!clean;input.onchange=refresh;
  label.append(input,el('span','',clean?v.path:v.file),el('b','tag '+(clean?'':'warn'),clean?bytes(v.size):v.different?'Diferente':'Adicional'));rows.append(label);return input
 });
 function button(parent,name,css,fn){const b=el('button',css,name);b.onclick=fn;parent.append(b);return b}
 for(const sel of [true,false])button(menu,sel?'Todos':'Ninguno','link',()=>{checks.forEach(c=>c.checked=sel);refresh()});
 menu.append(count);
 const selected=()=>list.filter((v,i)=>checks[i].checked);
 let result=null;
 button(bar,'Cancelar','button',()=>d.close());
 const apply=button(bar,clean?'Eliminar selección':'Aplicar selección','button primary',()=>{result=selected();d.close()});
 function refresh(){const active=selected();count.textContent=clean?bytes(active.reduce((n,f)=>n+f.size,0)):active.length+' de '+list.length+' se conservan';apply.disabled=clean&&!active.length}
 d.append(el('h2','',clean?'Limpiar archivos antiguos':'¿Qué mods quieres conservar?'),el('p','hint',hint),menu,rows,bar);
 d.onclose=()=>{d.onclose=null;finish(result)};refresh();d.showModal()
}
function reviewMods({id,files}){
 $('busy').hidden=true;
 const answer=keep=>{ $('busy').hidden=false;txt('busyLabel','Finalizando…');window.__TAURI__.core.invoke('mod_response',{id,keep}).catch(e=>toast(String(e),true)) };
 try{choices(files,false,items=>answer(items===null?null:items.map(m=>m.file)))}catch(e){answer(null)}
}
async function measure(items){
 if(busy){if(page==='storage')txt('usageSize','Vuelve a medir al terminar');return}
 $('inspectFiles').disabled=true;txt('usagePath',st.instanceDir);$('usagePath').title=st.instanceDir;
 txt('usageSize','Calculando…');txt('usageCount','');txt('disposable','Buscando archivos…');$('usageGroups').replaceChildren();$('usageBar').replaceChildren();
 disk=await run(items?'clean':'storage',{root:st.config.root,items:items||[]});
 if(!disk){txt('usageSize','Sin datos');txt('disposable','No se pudo medir la carpeta');return}
 txt('usageSize',bytes(disk.total));txt('usageCount',disk.files.toLocaleString('es-ES')+' archivos'+(disk.omitted?' · '+disk.omitted+' sin leer':''));
 const colors=['#a287ff','#60d9b8','#7cb7ff','#f5b779','#ec85a3','#77d2ea','#dfb1fa','#cfd66d','#9296c1','#a8b7c4'];
 Object.entries(disk.groups).sort((a,b)=>b[1]-a[1]).forEach(([name,size],i)=>{
  const dot=el('i'),piece=el('div'),row=el('div','usageRow');
  dot.style.background=piece.style.background=colors[i%colors.length];piece.style.flexGrow=String(size);
  row.append(dot,el('span','',name),el('b','',bytes(size)));$('usageGroups').append(row);$('usageBar').append(piece)
 });
 const sum=disk.items.reduce((n,f)=>n+f.size,0);
 txt('disposable',disk.items.length?bytes(sum)+' disponibles · '+disk.items.length+' archivos':'No hay archivos antiguos para limpiar');
 $('inspectFiles').disabled=!disk.items.length;
 if(items){const msg=bytes(disk.removed)+' eliminados · '+disk.skipped+' omitidos';log(msg,'ok');toast(msg)}
}
function reviewClean(){if(disk?.items.length)choices(disk.items,true,items=>{if(items?.length)measure(items)})}

function updateButton(state,label){
 const top=$('topUpdate');
 top.dataset.state=state;top.title=label;top.setAttribute('aria-label',label);
 top.disabled=state==='checking';
 top.innerHTML=icon(top.disabled?'refresh':'download')
}
async function checkLauncher(manual){
 const btn=$('checkApp'),top=$('topUpdate');
 if(btn.disabled)return;
 btn.disabled=true;txt('appUpdate','Consultando GitHub…');
 updateButton('checking','Buscando actualizaciones…');
 try{
  const [message,ready]=await window.__TAURI__.core.invoke('check_launcher');
  txt('appUpdate',message);if(manual||ready)toast(message);
  log(message,'ok');
  if(!ready)return;
  updateButton('ready','Actualizar y reiniciar ahora');
  const wait=ms=>new Promise(resolve=>setTimeout(resolve,ms));
  await new Promise(resolve=>{
   const timer=setTimeout(resolve,6000);
   top.onclick=()=>{clearTimeout(timer);resolve()}
  });
  for(;;){
   const editing=page==='settings'&&savedForm!==null&&JSON.stringify(readConfig())!==savedForm;
   if(editing||busy||dlg.open){
    const reason=editing?'Guarda tus cambios para reiniciar el launcher.':'Reinicio pendiente hasta terminar la operación.';
    txt('appUpdate',reason);top.onclick=()=>toast(reason);
    await wait(600);continue
   }
   busy=true;updateButton('checking','Reiniciando el launcher…');
   try{
    txt('appUpdate','Reiniciando el launcher…');
    if(await window.__TAURI__.core.invoke('restart_updated'))return
   }finally{busy=false}
   await wait(600)
  }
 }catch(e){
  txt('appUpdate','Se mantiene la versión instalada. Se volverá a intentar al abrir.');
  log('Actualización del launcher · '+String(e),'warn');
  if(manual)toast(String(e),true)
 }finally{
  btn.disabled=false;updateButton('idle','Buscar actualizaciones del launcher');
  top.onclick=()=>checkLauncher(true)
 }
}
$('checkApp').onclick=()=>checkLauncher(true);
$('topUpdate').onclick=()=>checkLauncher(true);