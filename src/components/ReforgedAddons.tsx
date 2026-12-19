import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import './reforged-addons.css';

type Release = { id: number; folder: string; name: string; author: string; description: string; version: string; category: string; windows: boolean; browser: boolean };
type Catalog = { requiredFolders: string[]; addons: Release[] };
type Installed = { folder: string; name: string; version?: string; releaseId?: number; managed: boolean; required: boolean };
const sections = [{id:'installed',label:'My Addons'},{id:'required',label:'Reforged Essentials'},{id:'recommended',label:'Recommended'},{id:'community',label:'Community Library'}] as const;

export function ReforgedAddons({browser,openExternal}:{browser:boolean;openExternal:(url:string)=>Promise<void>}) {
  const [section,setSection] = useState<string>('installed');
  const [catalog,setCatalog] = useState<Catalog|null>(null);
  const [installed,setInstalled] = useState<Installed[]>([]);
  const [search,setSearch] = useState('');
  const [error,setError] = useState('');
  const [notice,setNotice] = useState('');
  const [busy,setBusy] = useState(false);
  const [loading,setLoading] = useState(true);
  async function refresh() {
    setLoading(true); setError('');
    const [a,b] = await Promise.allSettled([invoke<Catalog>('reforged_addon_catalog'),invoke<Installed[]>('reforged_addon_list',{browser})]);
    if(a.status==='fulfilled') setCatalog(a.value); else { setCatalog(null); setError(String(a.reason)); }
    if(b.status==='fulfilled') setInstalled(b.value); else { setInstalled([]); setError(String(b.reason)); }
    setLoading(false);
  }
  useEffect(()=>{void refresh();},[browser]);
  const getInstalled = (folder:string)=>installed.find(item=>item.folder.toLowerCase()===folder.toLowerCase());
  const match = (...values:string[])=>values.join(' ').toLowerCase().includes(search.trim().toLowerCase());
  async function install(release:Release) {
    setBusy(true); setError('');setNotice('');
    try {
      await invoke('reforged_addon_install',{browser,releaseId:release.id});
      await refresh();
      setNotice(browser?'Addon saved to browser storage. Game loading integration is not connected yet.':'Addon installed. Restart Reforged to load it.');
    } catch(e){setError(String(e));} finally{setBusy(false);}
  }
  async function remove(item:Installed) {
    if(!window.confirm('Remove '+item.name+'? SavedVariables are not removed.')) return;
    setBusy(true);setError('');setNotice('');
    try{await invoke('reforged_addon_remove',{browser,folder:item.folder});await refresh();setNotice('Addon removed.');}
    catch(e){setError(String(e));}finally{setBusy(false);}
  }
  return <div className="pal-addons">
    <div className="hub-panel-heading"><div><span className="hub-kicker">REFORGED · {browser?'BROWSER':'WINDOWS'}</span><h2>Addon Manager</h2></div><button onClick={()=>void refresh()} disabled={busy||loading}>Refresh</button></div>
    <div className="pal-addon-tabs" aria-label="Addon categories">{sections.map(s=><button key={s.id} aria-pressed={section===s.id} onClick={()=>setSection(s.id)}>{s.label}</button>)}</div>
    <div className="pal-addon-tools"><input aria-label="Search addons" placeholder="Search addons" value={search} onChange={e=>setSearch(e.target.value)}/><button onClick={()=>void openExternal('https://playaethro.online/games/reforged/addons')}>Website library ↗</button></div>
    {browser&&<p className="pal-addon-note">Browser packages are saved locally; connecting them to the game filesystem is still in development.</p>}
    {error&&<p className="error" role="alert">{error}</p>}{notice&&<p role="status">{notice}</p>}{loading&&<p>Loading addons…</p>}
    <div className="pal-addon-grid">
    {section==='installed' ? installed.filter(i=>match(i.name,i.folder)).map(i=>{
      const release=catalog?.addons.find(r=>r.folder.toLowerCase()===i.folder.toLowerCase()&&(browser?r.browser:r.windows));
      return <article key={i.folder} className="pal-addon-card"><h3>{i.name}</h3><p>{i.version?'v'+i.version:'Local installation'} · {i.required?'Game-managed':i.managed?'PAL-managed':'Manually installed'}</p>
        {i.managed&&!i.required&&<div className="pal-addon-actions">{release&&release.id!==i.releaseId&&<button disabled={busy} onClick={()=>void install(release)}>Update</button>}<button disabled={busy} onClick={()=>void remove(i)}>Remove</button></div>}
      </article>;
    }) : (catalog?.addons??[]).filter(r=>r.category===section&&match(r.name,r.author,r.description)).map(r=>{
      const i=getInstalled(r.folder), compatible=browser?r.browser:r.windows;
      return <article key={r.id} className="pal-addon-card"><h3>{r.name}</h3><span>By {r.author} · v{r.version}</span><p>{r.description}</p><small>{[r.windows?'Windows':'',r.browser?'Browser':''].filter(Boolean).join(' · ')}</small>
        <button disabled={busy||!compatible||r.category==='required'||!!i?.required||!!(i&&!i.managed)||i?.releaseId===r.id} onClick={()=>void install(r)}>{r.category==='required'||i?.required?'Game updater':!compatible?'Not compatible':i?.releaseId===r.id?'Installed':i&&!i.managed?'Manually installed':i?'Update':'Install'}</button></article>;
    })}
    </div>
    {section==='required'&&<div className="pal-addon-note"><strong>Required game addons</strong><p>{catalog?.requiredFolders.join(', ')||'Managed by the game update manifest.'}</p></div>}
    {!loading&&section==='installed'&&!installed.length&&<p>No local addons detected.</p>}
    {!loading&&section!=='installed'&&!(catalog?.addons??[]).some(r=>r.category===section&&match(r.name,r.author,r.description))&&<p>No matching published packages.</p>}
    </div>;
}
