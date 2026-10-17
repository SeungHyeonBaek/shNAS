use crate::{auth,catalog,config::Config,db,paths};
use anyhow::{Context,Result};
use rusqlite::params;
use std::{collections::{HashMap,HashSet},ffi::CString,fs,mem::size_of,path::{Path,PathBuf},thread,time::{Duration,Instant}};

#[derive(Clone,Debug)]struct Watch{namespace:String,root:PathBuf,dir:PathBuf}
fn scope_roots(config:&Config)->Result<Vec<(String,PathBuf)>>{
    let conn=db::open_readonly(&config.db)?;let users={let mut statement=conn.prepare("SELECT id FROM users WHERE state IN ('active','password_change_required')")?;statement.query_map([],|row|row.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?};let teams={let mut statement=conn.prepare("SELECT id,storage FROM team_folders")?;statement.query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?};
    let mut roots=vec![("shared".into(),config.root.join("shared"))];for user in users{roots.push((format!("home:{user}"),config.root.join("homes").join(user)));}for(id,storage)in teams{roots.push((format!("team:{id}"),config.root.join("teams").join(storage)));}
    let mut resolved=Vec::with_capacity(roots.len());for(namespace,root)in roots{match crate::namespace_move::resolve_root(&conn,config,&namespace,&root,false){Ok(root)=>resolved.push((namespace,root)),Err(_)=>{let _=health(config,&namespace,"unavailable","namespace-location-unavailable");}}}Ok(resolved)
}
fn health(config:&Config,namespace:&str,state:&str,error:&str)->Result<()>{
    db::open(&config.db)?.execute("INSERT INTO catalog_state(namespace,generation,last_scan,dirty,updated,watch_state,watch_updated,watch_error) VALUES(?,0,0,1,?,?,?,?) ON CONFLICT(namespace) DO UPDATE SET watch_state=excluded.watch_state,watch_updated=excluded.watch_updated,watch_error=excluded.watch_error",params![namespace,auth::now(),state,auth::now(),error])?;Ok(())
}
fn add_watch(fd:i32,watches:&mut HashMap<i32,Watch>,seen:&mut HashSet<PathBuf>,namespace:&str,root:&Path,dir:&Path)->Result<()>{
    if seen.contains(dir){return Ok(())}let metadata=fs::symlink_metadata(dir)?;if metadata.file_type().is_symlink()||!metadata.is_dir(){return Ok(())}
    let name=CString::new(dir.as_os_str().as_encoded_bytes())?;let mask=libc::IN_CREATE|libc::IN_DELETE|libc::IN_MOVED_FROM|libc::IN_MOVED_TO|libc::IN_CLOSE_WRITE|libc::IN_ATTRIB|libc::IN_DELETE_SELF|libc::IN_MOVE_SELF|libc::IN_ONLYDIR|libc::IN_DONT_FOLLOW;
    let descriptor=unsafe{libc::inotify_add_watch(fd,name.as_ptr(),mask)};if descriptor<0{return Err(std::io::Error::last_os_error().into())}
    seen.insert(dir.to_path_buf());watches.insert(descriptor,Watch{namespace:namespace.to_owned(),root:root.to_path_buf(),dir:dir.to_path_buf()});Ok(())
}
fn add_tree(fd:i32,watches:&mut HashMap<i32,Watch>,seen:&mut HashSet<PathBuf>,namespace:&str,root:&Path,start:&Path)->Result<()>{
    if !start.is_dir(){return Ok(())}
    for result in walkdir::WalkDir::new(start).follow_links(false).into_iter().filter_entry(|entry|entry.path().strip_prefix(root).is_ok_and(|relative|!paths::reserved_scope_path(relative))){
        let entry=result?;if entry.file_type().is_dir(){add_watch(fd,watches,seen,namespace,root,entry.path())?;}
    }Ok(())
}
fn remove_watch(fd:i32,watches:&mut HashMap<i32,Watch>,seen:&mut HashSet<PathBuf>,descriptor:i32){if let Some(watch)=watches.remove(&descriptor){seen.remove(&watch.dir);unsafe{libc::inotify_rm_watch(fd,descriptor);}}}
/// Root discovery is O(namespaces), not O(files). A recursive walk is reserved
/// for an unwatched/new scope, a newly arrived directory, or explicit recovery.
fn refresh_roots(fd:i32,watches:&mut HashMap<i32,Watch>,seen:&mut HashSet<PathBuf>,config:&Config,recover:bool)->Result<bool>{
    let mut degraded=false;let roots=scope_roots(config)?;let wanted=roots.iter().map(|(_,root)|root.clone()).collect::<HashSet<_>>();
    let removed=watches.iter().filter(|(_,watch)|!wanted.contains(&watch.root)).map(|(descriptor,_)|*descriptor).collect::<Vec<_>>();for descriptor in removed{remove_watch(fd,watches,seen,descriptor);}
    for(namespace,root)in roots{
        if !recover&&seen.contains(&root){continue}
        match add_tree(fd,watches,seen,&namespace,&root,&root){Ok(())=>{let _=health(config,&namespace,"healthy","");},Err(error)=>{degraded=true;let _=catalog::mark_dirty(config,&namespace,".","catalog.watch-degraded",None);let _=health(config,&namespace,"degraded","watch-registration-failed");eprintln!("catalog-watch-registration: {namespace}: {error}");}}
    }Ok(degraded)
}
fn relative(root:&Path,path:&Path)->String{path.strip_prefix(root).ok().map(|path|{let value=path.to_string_lossy().replace('\\',"/");if value.is_empty(){".".into()}else{value}}).unwrap_or_else(||".".into())}

pub fn run(config:Config)->Result<()>{
    let fd=unsafe{libc::inotify_init1(libc::IN_NONBLOCK|libc::IN_CLOEXEC)};if fd<0{return Err(std::io::Error::last_os_error().into())}
    struct Fd(i32);impl Drop for Fd{fn drop(&mut self){unsafe{libc::close(self.0);}}}let _fd=Fd(fd);
    let mut watches=HashMap::new();let mut seen=HashSet::new();let mut recovery_required=refresh_roots(fd,&mut watches,&mut seen,&config,false)?;
    // Register first, then request one recovery pass for the startup gap. An
    // earlier boot scan may have finished before these watches were installed.
    let _=catalog::mark_all_dirty(&config,"catalog.watch-startup");
    let mut discovered=Instant::now();let mut recovered=Instant::now();let mut buffer=vec![0u8;256*1024];
    loop{
        if discovered.elapsed()>=Duration::from_secs(5){recovery_required|=refresh_roots(fd,&mut watches,&mut seen,&config,false)?;discovered=Instant::now();}
        if recovery_required&&recovered.elapsed()>=Duration::from_secs(30){recovery_required=refresh_roots(fd,&mut watches,&mut seen,&config,true)?;recovered=Instant::now();}
        let bytes=unsafe{libc::read(fd,buffer.as_mut_ptr().cast(),buffer.len())};if bytes<0{let error=std::io::Error::last_os_error();if error.kind()==std::io::ErrorKind::WouldBlock||error.kind()==std::io::ErrorKind::Interrupted{thread::sleep(Duration::from_millis(100));continue}return Err(error.into())}if bytes==0{thread::sleep(Duration::from_millis(100));continue}
        let mut offset=0usize;let mut pending=HashMap::<(String,String),u32>::new();
        while offset+size_of::<libc::inotify_event>()<=bytes as usize{
            let event=unsafe{std::ptr::read_unaligned(buffer.as_ptr().add(offset).cast::<libc::inotify_event>())};let total=size_of::<libc::inotify_event>().checked_add(event.len as usize).context("invalid-inotify-event")?;if offset+total>bytes as usize{recovery_required=true;let _=catalog::mark_all_dirty(&config,"catalog.inotify-truncated");break}
            if event.mask&libc::IN_Q_OVERFLOW!=0{let _=catalog::mark_all_dirty(&config,"catalog.inotify-overflow");for(namespace,_)in scope_roots(&config)?{let _=health(&config,&namespace,"degraded","event-overflow");}recovery_required=true;offset+=total;continue}
            if let Some(watch)=watches.get(&event.wd).cloned(){
                let name_bytes=&buffer[offset+size_of::<libc::inotify_event>()..offset+total];let name=std::ffi::CStr::from_bytes_until_nul(name_bytes).ok().and_then(|name|name.to_str().ok()).filter(|name|!name.is_empty());
                let path=name.map(|name|watch.dir.join(name)).unwrap_or_else(||watch.dir.clone());let rel=relative(&watch.root,&path);if paths::reserved_scope_path(Path::new(&rel)){offset+=total;continue}pending.insert((watch.namespace.clone(),rel),event.mask);
                if event.mask&libc::IN_ISDIR!=0&&event.mask&(libc::IN_CREATE|libc::IN_MOVED_TO)!=0{if add_tree(fd,&mut watches,&mut seen,&watch.namespace,&watch.root,&path).is_err(){let _=health(&config,&watch.namespace,"degraded","watch-registration-failed");recovery_required=true;}}
                if event.mask&(libc::IN_DELETE_SELF|libc::IN_MOVE_SELF|libc::IN_IGNORED)!=0{remove_watch(fd,&mut watches,&mut seen,event.wd);}
            }offset+=total;
        }
        // Coalesce duplicate close/attribute events in this kernel batch. The
        // filesystem observation, not event order, determines the final row.
        for((namespace,path),mask)in pending{let kind=if mask&(libc::IN_DELETE|libc::IN_MOVED_FROM|libc::IN_DELETE_SELF)!=0{"file.external-delete"}else{"catalog.inotify"};if catalog::mark_dirty(&config,&namespace,&path,kind,None).is_err(){recovery_required=true;}}
    }
}
#[cfg(test)]mod tests{use super::*;
    #[test]fn relative_paths_are_stable(){let root=Path::new("/tmp/a");assert_eq!(relative(root,root),".");assert_eq!(relative(root,&root.join("x/y")),"x/y");}
    #[test]fn root_discovery_does_not_reenumerate_existing_descendants(){
        let temporary=tempfile::tempdir().unwrap();let config=Config::test(temporary.path());db::initialize(&config).unwrap();let root=config.root.join("shared");fs::create_dir_all(root.join("before")).unwrap();let fd=unsafe{libc::inotify_init1(libc::IN_NONBLOCK|libc::IN_CLOEXEC)};assert!(fd>=0);let mut watches=HashMap::new();let mut seen=HashSet::new();refresh_roots(fd,&mut watches,&mut seen,&config,false).unwrap();assert!(seen.contains(&root.join("before")));fs::create_dir(root.join("after")).unwrap();refresh_roots(fd,&mut watches,&mut seen,&config,false).unwrap();assert!(!seen.contains(&root.join("after")),"normal discovery must not walk existing trees");refresh_roots(fd,&mut watches,&mut seen,&config,true).unwrap();assert!(seen.contains(&root.join("after")));unsafe{libc::close(fd);}
    }
}
