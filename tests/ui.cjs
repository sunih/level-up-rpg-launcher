// Optional browser smoke test. Uses a disposable profile and an in-memory mock of Tauri.
const {chromium}=require('playwright-core');
const assert=require('node:assert/strict');
const path=require('node:path');
const {pathToFileURL}=require('node:url');

async function main(){
 const browser=await chromium.launch({executablePath:process.env.CHROME_PATH,headless:true});
 try{
  const page=await browser.newPage();
  page.setDefaultTimeout(4000);
  const errors=[];
  page.on('pageerror',err=>errors.push(err.message));
  await page.addInitScript(()=>{
   const state={
    config:{kind:'auto',root:'test',executable:'',args:[],instanceId:'',closeOnPlay:true,verifyPackOnStart:true},
    known:{instances:[],launchers:[]},instanceDir:'test',portable:'test',packChecked:true,
    plan:{name:'Prism Launcher'},branch:'main',remoteCommit:'abcd123',mcVersion:'1.21.1',neoforge:'21.1.268',
    githubLoggedIn:true,githubUser:'demo',hasLocalServer:false,clientModsCount:83,manifestCount:83,
    extras:['extra.jar'],localSizes:{'extra.jar':99999999},
    mods:Array.from({length:83},(_,i)=>({file:'adventure-'+i+'-neoforge-1.21.1.jar',size:500000+i,installed:i>=2,mismatch:i===1})),
   };
   state.missingClientMods=state.mods.slice(0,2);
   window.calls=[];
   window.__TAURI__={window:{getCurrentWindow:()=>({isMaximized:async()=>false})},event:{listen:async()=>{}},core:{
    invoke:async(cmd,data)=>{
     if(cmd==='check_launcher')return ['OK',!!window.ready];
     if(cmd==='restart_updated'){window.restarted=true;return true}
     if(cmd!=='request')return;
     const {action,payload}=data;window.calls.push(action);
     if(action==='save'){
      state.config=payload;
      if(payload.kind==='sk')state.plan={kind:'sk',name:'SKlauncher',direct:false};
     }
     if(action==='pick'&&payload.skData)return 'Datos existentes';
     if(action==='play')return {close:false,message:'OK'};
     if(action==='storage')return {root:'test',items:[],files:7,free:123456789,total:123456,groups:{Mods:123456},largest:[[9999,'mods/demo.jar']]};
     if(action==='backups')return ['backup.jar','extra.jar'].map((file,i)=>({file,occupied:!!i,size:999,batch:'20261230-222650-659993600'}));
     if(action==='restore_mod')state.extras.push(payload.entry.file);
     return structuredClone(state);
    }
   }};
  });
  await page.goto(pathToFileURL(path.resolve(__dirname,'../web/index.html')).href);
  const click=s=>page.locator(s).first().click();
  const nav=s=>click('nav [data-go="'+s+'"]');
  const count=()=>page.locator('#modList .modline').count();
  await page.waitForSelector('#modState.warn');
  for(const [width,height] of [[1090,838],[870,586],[1366,768]]){
   await page.setViewportSize({width,height});
   for(const name of ['home','mods','settings','storage','activity','server']){
    await nav(name);
    await page.waitForSelector('#'+name);
    const overflow=await page.locator('main').evaluate(n=>n.scrollWidth-n.clientWidth);
    assert.ok(overflow<2,name+' horizontal overflow '+overflow);
    if(process.env.UI_SCREENSHOTS&&['home','mods','storage','settings'].includes(name))
     await page.screenshot({path:path.join(process.env.UI_SCREENSHOTS,name+width+'.png')});
   }
  }
  await nav('mods');
  assert.equal(await count(),84);
  await page.keyboard.press('Control+f');
  await page.fill('#search','adventure-25');
  await page.waitForFunction(()=>document.querySelectorAll('#modList .modline').length===1);
  await page.fill('#search','');
  await page.waitForFunction(()=>document.querySelectorAll('#modList .modline').length===84);
  await click('[data-scope="mismatch"]');assert.equal(await count(),1);
  await click('[data-scope="missing"]');assert.equal(await page.locator('#modList .removeMod').count(),0);
  await click('[data-scope="all"]');
  await page.selectOption('#sortMods','size');
  assert.match(await page.locator('#modList .modline').first().textContent(),/extra.jar/);
  await click('#modList .removeMod');await click('#modalButtons [data-act="dismiss"]');
  assert.equal(await page.evaluate(()=>window.calls.includes('remove_mod')),false);
  await click('[data-act="backups"]');
  assert.equal(await page.locator('#backupList button:disabled').count(),1);
  await click('#backupList button');await click('#confirm');
  assert.equal(await count(),1);
  assert.match(await page.locator('#modList').textContent(),/backup.jar/);
  await nav('settings');
  await click('#autoCheck');await nav('home');
  assert.equal(await page.locator('#dialog').isVisible(),true);
  await click('#confirm');await page.waitForSelector('#home');
  assert.equal(await page.evaluate(()=>window.calls.includes('save')),true);
  await nav('settings');
  await page.selectOption('#kind','sk');
  await page.waitForSelector('#skSettings');
  await click('#skClassic summary');
  await click('[data-act="pickSk"]');
  assert.equal(await page.inputValue('#skData'),'Datos existentes');
  await click('[data-act="resetSk"]');
  assert.equal(await page.inputValue('#skData'),'');
  await click('[data-act="save"]');
  await nav('home');
  await click('#play');
  await click('#confirm');
  assert.match(await page.textContent('#modalTitle'),/SKlauncher/);
  assert.equal(await page.textContent('#modalText code'),'test');
  if(process.env.UI_SCREENSHOTS)await page.screenshot({path:path.join(process.env.UI_SCREENSHOTS,'sk.png')});
  await click('#confirm');
  assert.equal(await page.evaluate(()=>window.calls.includes('play')),true);
  await page.keyboard.press('Control+f');
  assert.equal(await page.evaluate(()=>document.activeElement.id),'search');
  await nav('settings');
  await click('#autoCheck');
  await page.evaluate(()=>window.ready=true);
  await click('#topUpdate');await page.waitForSelector('#restartNow');
  assert.equal(await page.evaluate(()=>window.restarted),undefined);
  await click('[data-act="reset"]');
  await page.waitForFunction(()=>document.querySelector('#restartNow').textContent.includes('Reiniciar'));
  await click('#restartNow');
  await page.waitForFunction(()=>window.restarted);
  assert.deepEqual(errors,[]);
  console.log('UI OK');
 }finally{await browser.close()}
}
main().catch(err=>{console.error(err);process.exitCode=1});

