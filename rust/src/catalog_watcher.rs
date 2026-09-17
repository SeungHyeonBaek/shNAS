use crate::{catalog, config::Config, db};
use anyhow::Result;
use std::{collections::{HashMap,HashSet},ffi::{CStr,CString},fs,mem::size_of,path::{Path,PathBuf},thread,time::{Duration,Instant}};

#[derive(Clone,Debug)]struct Watch{namespace:String,root:PathBuf,dir:PathBuf}

fn scope_roots(config:&Config)->Result<Vec<(String,PathBuf)>>{
    let conn=db::open_readonly(&config.db)?;let users={let mut s=conn.prepare("SELECT id FROM users WHERE state IN ('active','password_change_required')")?;s.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?};let teams={let mut s=conn.prepare("SELECT id,storage FROM team_folders")?;s.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?};drop(conn);
    let mut out=vec![("shared".into(),config.root.join("shared"))];for user in users{out.push((format!("home:{user}"),config.root.join("homes").join(user)));}for(id,storage)in teams{out.push((format!("team:{id}"),config.root.join("teams").join(storage)));}Ok(out)
}
fn add_watch(fd:i32,watches:&mut HashMap<i32,Watch>,seen:&mut HashSet<PathBuf>,namespace:&str,root:&Path,dir:&Path)->Result<()>{
    if !seen.insert(dir.to_path_buf()){return Ok(())}let meta=match fs::symlink_metadata(dir){Ok(v)=>v,Err(_)=>return Ok(())};if meta.file_type().is_symlink()||!meta.is_dir(){return Ok(())}let c=CString::new(dir.as_os_str().as_encoded_bytes())?;let mask=libc::IN_CREATE|libc::IN_DELETE|libc::IN_MOVED_FROM|libc::IN_MOVED_TO|libc::IN_CLOSE_WRITE|libc::IN_ATTRIB|libc::IN_DELETE_SELF|libc::IN_MOVE_SELF;let wd=unsafe{libc::inotify_add_watch(fd,c.as_ptr(),mask)};if wd<0{return Err(std::io::Error::last_os_error().into())}watches.insert(wd,Watch{namespace:namespace.to_owned(),root:root.to_path_buf(),dir:dir.to_path_buf()});Ok(())
}
fn add_tree(fd:i32,watches:&mut HashMap<i32,Watch>,seen:&mut HashSet<PathBuf>,namespace:&str,root:&Path,start:&Path)->Result<()> {
    if !start.is_dir(){return Ok(())}for item in walkdir::WalkDir::new(start).follow_links(false).into_iter().filter_map(Result::ok){if !item.file_type().is_dir(){continue}let rel=item.path().strip_prefix(root).unwrap_or(item.path());if rel.components().any(|c|c.as_os_str().to_string_lossy().starts_with('.')){continue}let _=add_watch(fd,watches,seen,namespace,root,item.path());}Ok(())
}
fn refresh(fd:i32,watches:&mut HashMap<i32,Watch>,seen:&mut HashSet<PathBuf>,config:&Config)->Result<()> {for(namespace,root)in scope_roots(config)?{let _=add_tree(fd,watches,seen,&namespace,&root,&root);}Ok(())}
fn relative(root:&Path,path:&Path)->String{path.strip_prefix(root).ok().map(|p|{let s=p.to_string_lossy().replace('\\',"/");if s.is_empty(){".".into()}else{s}}).unwrap_or_else(||".".into())}

pub fn run(config:Config)->Result<()> {
    let fd=unsafe{libc::inotify_init1(libc::IN_NONBLOCK|libc::IN_CLOEXEC)};if fd<0{return Err(std::io::Error::last_os_error().into())}struct Fd(i32);impl Drop for Fd{fn drop(&mut self){unsafe{libc::close(self.0);}}}let _fd=Fd(fd);
    let mut watches=HashMap::new();let mut seen=HashSet::new();refresh(fd,&mut watches,&mut seen,&config)?;let mut refreshed=Instant::now();let mut buffer=vec![0u8;256*1024];
    loop{
        if refreshed.elapsed()>=Duration::from_secs(30){seen.clear();let _=refresh(fd,&mut watches,&mut seen,&config);refreshed=Instant::now();}
        let n=unsafe{libc::read(fd,buffer.as_mut_ptr().cast(),buffer.len())};if n<0{let error=std::io::Error::last_os_error();if error.kind()==std::io::ErrorKind::WouldBlock{thread::sleep(Duration::from_millis(250));continue}return Err(error.into())}if n==0{thread::sleep(Duration::from_millis(250));continue}
        let mut offset=0usize;while offset+size_of::<libc::inotify_event>()<=n as usize{let event=unsafe{&*(buffer.as_ptr().add(offset).cast::<libc::inotify_event>())};let total=size_of::<libc::inotify_event>()+event.len as usize;if offset+total>n as usize{break}if event.mask&libc::IN_Q_OVERFLOW!=0{let _=catalog::mark_all_dirty(&config,"catalog.inotify-overflow");offset+=total;continue}
            if let Some(watch)=watches.get(&event.wd).cloned(){let name=if event.len==0{None}else{let ptr=unsafe{buffer.as_ptr().add(offset+size_of::<libc::inotify_event>()).cast::<libc::c_char>()};unsafe{CStr::from_ptr(ptr)}.to_str().ok().filter(|v|!v.is_empty()).map(str::to_owned)};if name.as_deref().is_some_and(|v|v.starts_with('.')){offset+=total;continue}let path=name.as_deref().map(|v|watch.dir.join(v)).unwrap_or_else(||watch.dir.clone());let rel=relative(&watch.root,&path);let _=catalog::mark_dirty(&config,&watch.namespace,&rel,"catalog.inotify",None);if event.mask&libc::IN_ISDIR!=0&&event.mask&(libc::IN_CREATE|libc::IN_MOVED_TO)!=0{let _=add_tree(fd,&mut watches,&mut seen,&watch.namespace,&watch.root,&path);}if event.mask&(libc::IN_DELETE_SELF|libc::IN_MOVE_SELF|libc::IN_IGNORED)!=0{watches.remove(&event.wd);seen.remove(&watch.dir);}}
            offset+=total;
        }
    }
}

#[cfg(test)]mod tests{use super::*;#[test]fn relative_paths_are_stable(){let root=Path::new("/tmp/a");assert_eq!(relative(root,root),".");assert_eq!(relative(root,&root.join("x/y")),"x/y");}}
