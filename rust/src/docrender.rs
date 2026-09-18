use crate::render_process;
use anyhow::{bail, Context, Result};
use axum::{body::Body, extract::State, http::{HeaderMap, StatusCode}, response::Response, routing::{get, post}, Router};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{collections::HashSet, path::{Path, PathBuf}, sync::Arc, time::Duration};
use tokio::{fs, io::{AsyncReadExt,AsyncWriteExt}, process::Command, time::timeout};

#[derive(Clone)]
struct RenderConfig {
    secret: String,
    max_body: u64,
    timeout: Duration,
    preview_edge: u32,
    archive_max_entries: usize,
    text_max: usize,
    max_output: usize,
    slots: Arc<tokio::sync::Semaphore>,
    text_slots: Arc<tokio::sync::Semaphore>,
}

fn office_suffixes() -> HashSet<&'static str> { [
    ".doc",".docx",".odt",".rtf",".dot",".dotx",".wps",".pages",
    ".xls",".xlsx",".ods",".xlsm",".csv",".tsv",".numbers",
    ".ppt",".pptx",".odp",".pps",".ppsx",".key",
].into_iter().collect() }
fn image_suffixes() -> HashSet<&'static str> { [
    ".psd",".psb",".ai",".eps",".ps",".xps",".ttf",".otf",".dng",".cr2",".cr3",".nef",".arw",".orf",".rw2",".raf",".pef",".srw",".dcr",".x3f",".svg",".ico",".tga",".pcx",".xcf",".dds",".exr",".hdr",".jp2",".j2k",".tif",".tiff",".heic",".heif",
].into_iter().collect() }
fn text_thumb_suffixes() -> HashSet<&'static str> { [
    ".txt",".md",".log",".csv",".tsv",".json",".yml",".yaml",".xml",".ini",".conf",".toml",".sql",".js",".mjs",".ts",".py",".java",".c",".cc",".cpp",".h",".hpp",".go",".rs",".rb",".php",".sh",".bash",".css",".html",".htm",".tex",
].into_iter().collect() }
fn archive_suffixes() -> HashSet<&'static str> { [
    ".zip",".7z",".rar",".tar",".gz",".tgz",".bz2",".tbz2",".xz",".txz",".iso",".cab",".lzh",".cbz",".cbr",".jar",".war",".apk",".lz4",".zst",".arj",".z",
].into_iter().collect() }

fn reply(status: StatusCode, body: impl Into<Body>, content_type: &'static str) -> Response {
    let mut r = Response::new(body.into());
    *r.status_mut() = status;
    r.headers_mut().insert("content-type", content_type.parse().unwrap());
    r.headers_mut().insert("cache-control", "no-store".parse().unwrap());
    r
}
fn json_reply(status: StatusCode, value: Value) -> Response {
    reply(status, serde_json::to_vec(&value).unwrap_or_default(), "application/json; charset=utf-8")
}
fn err(status: StatusCode, code: &str) -> Response { json_reply(status, json!({"error":code})) }

async fn health() -> Response {
    let which = |name:&str| std::process::Command::new("sh").args(["-c", &format!("command -v {name} >/dev/null 2>&1")]).status().is_ok_and(|s|s.success());
    json_reply(StatusCode::OK, json!({"status":"ok","tools":{"soffice":which("soffice"),"magick":which("magick"),"bsdtar":which("bsdtar"),"gs":which("gs")}}))
}

async fn write_body(body: Body, target: &Path, limit: u64) -> Result<u64> {
    let mut stream = body.into_data_stream();
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(target).await?;
    let mut total = 0u64;
    while let Some(next) = stream.next().await {
        let chunk = next?;
        total = total.checked_add(chunk.len() as u64).context("body-too-large")?;
        if total > limit { bail!("body-too-large") }
        f.write_all(&chunk).await?;
    }
    f.flush().await?;
    Ok(total)
}

async fn run_cmd(cmd: Command, duration: Duration) -> Result<std::process::Output> {
    render_process::run(cmd,duration,render_process::DIAGNOSTIC_STDOUT).await
}

async fn read_rendered(path: &Path, max: usize) -> Result<Vec<u8>> {
    let mut options=fs::OpenOptions::new();
    options.read(true).custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC);
    let file=options.open(path).await?;let meta=file.metadata().await?;
    if !meta.is_file() { bail!("render-invalid-output"); }
    if meta.len()>max as u64 { bail!("render-output-too-large"); }
    let mut bytes=Vec::with_capacity((meta.len() as usize).min(65536));
    file.take(max as u64+1).read_to_end(&mut bytes).await?;
    if bytes.len()>max { bail!("render-output-too-large"); }
    Ok(bytes)
}

async fn convert_office(source:&Path, workspace:&Path, target:&str, cfg:&RenderConfig) -> Result<PathBuf> {
    let out = workspace.join("out"); fs::create_dir_all(&out).await?;
    let profile = workspace.join("profile");
    let mut cmd=Command::new("soffice");
    cmd.arg(format!("-env:UserInstallation=file://{}",profile.display()))
        .args(["--headless","--norestore","--invisible","--nolockcheck","--nodefault","--nofirststartwizard","--convert-to",target,"--outdir"])
        .arg(&out).arg(source);
    let output=run_cmd(cmd,cfg.timeout).await?;
    let extension=target.split(':').next().unwrap_or(target);
    let produced=out.join(format!("{}.{}",source.file_stem().and_then(|v|v.to_str()).unwrap_or("input"),extension));
    if fs::metadata(&produced).await.ok().is_some_and(|m|m.len()>0){return Ok(produced)}
    bail!("office-convert-failed: {}",String::from_utf8_lossy(if output.stderr.is_empty(){&output.stdout}else{&output.stderr}).chars().rev().take(400).collect::<String>().chars().rev().collect::<String>())
}

async fn convert_image(source:&Path, workspace:&Path, cfg:&RenderConfig) -> Result<PathBuf> {
    let suffix=source.extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_lowercase();
    let mut raster=source.to_path_buf();
    if matches!(suffix.as_str(),"heic"|"heif") {
        raster=workspace.join("heif.jpg");
        let mut cmd=Command::new("heif-convert");cmd.args(["--quiet","-q","84"]).arg(source).arg(&raster);
        let _=run_cmd(cmd,cfg.timeout).await?;
        if !fs::metadata(&raster).await.ok().is_some_and(|m|m.len()>0){bail!("heif-convert-failed")}
    }
    let produced=workspace.join("preview.jpg");
    let mut cmd=Command::new("magick");cmd.arg(format!("{}[0]",raster.display())).args(["-auto-orient","-background","white","-flatten","-resize",&format!("{}x{}>",cfg.preview_edge,cfg.preview_edge),"-quality","84"]).arg(&produced);
    let output=run_cmd(cmd,cfg.timeout).await?;
    if fs::metadata(&produced).await.ok().is_some_and(|m|m.len()>0){return Ok(produced)}
    bail!("image-convert-failed: {}",String::from_utf8_lossy(if output.stderr.is_empty(){&output.stdout}else{&output.stderr}))
}

async fn convert_thumbnail(source:&Path, workspace:&Path, suffix:&str, edge:u32, cfg:&RenderConfig)->Result<PathBuf>{
    let mut raster=source.to_path_buf();
    if office_suffixes().contains(suffix){raster=convert_office(source,workspace,"pdf",cfg).await?;}
    let produced=workspace.join("thumb.jpg");
    let mut cmd=Command::new("magick");cmd.args(["-density","110"]).arg(format!("{}[0]",raster.display())).args(["-auto-orient","-background","white","-flatten","-alpha","remove","-resize",&format!("{edge}x{edge}>"),"-quality","80"]).arg(&produced);
    let output=run_cmd(cmd,cfg.timeout).await?;
    if fs::metadata(&produced).await.ok().is_some_and(|m|m.len()>0){return Ok(produced)}
    bail!("thumbnail-convert-failed: {}",String::from_utf8_lossy(if output.stderr.is_empty(){&output.stdout}else{&output.stderr}))
}

async fn convert_text_thumbnail(source:&Path,workspace:&Path,edge:u32,cfg:&RenderConfig)->Result<PathBuf>{
    let mut raw=Vec::with_capacity(4096);fs::File::open(source).await?.take(4096).read_to_end(&mut raw).await?;let text=String::from_utf8_lossy(&raw).replace('\t',"    ");
    let body=text.lines().take(14).map(|l|l.chars().take(64).collect::<String>()).collect::<Vec<_>>().join("\n");
    let caption=workspace.join("caption.txt");fs::write(&caption,if body.is_empty(){" ".as_bytes()}else{body.as_bytes()}).await?;
    let produced=workspace.join("thumb.jpg");
    for pango in [true,false] {
        let mut cmd=Command::new("magick");cmd.args(["-background","white","-fill","#252621"]);
        if pango{cmd.args(["-font","Noto-Sans-CJK-KR","-pointsize","13"]).arg(format!("pango:@{}",caption.display()));}else{cmd.args(["-pointsize","13"]).arg(format!("text:{}",caption.display()));}
        cmd.args(["-bordercolor","white","-border","10","-resize",&format!("{edge}x{edge}>"),"-quality","80"]).arg(&produced);
        let _=run_cmd(cmd,cfg.timeout.min(Duration::from_secs(45))).await;
        if fs::metadata(&produced).await.ok().is_some_and(|m|m.len()>0){return Ok(produced)}
    }
    bail!("text-thumbnail-failed")
}

fn normalized_text(raw:&[u8],max:usize)->(String,bool){
    let decoded=String::from_utf8_lossy(raw);let mut out=String::with_capacity(decoded.len().min(max));let mut truncated=false;
    for c in decoded.chars(){let mapped=match c{'\r'=>'\n','\n'|'\t'=>c,c if c.is_control()=>' ',_=>c};if out.len().saturating_add(mapped.len_utf8())>max{truncated=true;break}out.push(mapped)}
    if raw.len()>max{truncated=true}(out,truncated)
}
async fn read_text_output(path:&Path,max:usize)->Result<(String,bool)>{let file=fs::File::open(path).await?;let mut raw=Vec::with_capacity(max.saturating_add(1));file.take(max.saturating_add(1) as u64).read_to_end(&mut raw).await?;Ok(normalized_text(&raw,max))}
async fn extract_text(source:&Path,workspace:&Path,suffix:&str,cfg:&RenderConfig)->Result<(String,bool)>{
    if text_thumb_suffixes().contains(suffix){return read_text_output(source,cfg.text_max).await}
    let pdf=if suffix==".pdf"{source.to_path_buf()}else if office_suffixes().contains(suffix){convert_office(source,workspace,"pdf",cfg).await?}else{bail!("unsupported-suffix")};
    let produced=workspace.join("content.txt");let mut cmd=Command::new("gs");cmd.args(["-dSAFER","-dBATCH","-dNOPAUSE","-q","-sDEVICE=txtwrite"]).arg(format!("-sOutputFile={}",produced.display())).arg(&pdf);let output=run_cmd(cmd,cfg.timeout).await?;if !output.status.success()||!fs::metadata(&produced).await.ok().is_some_and(|m|m.is_file()){bail!("text-extract-failed")}read_text_output(&produced,cfg.text_max).await
}

fn mtree_unescape(input:&[u8])->String{let mut out=Vec::new();let mut i=0;while i<input.len(){if input[i]==b'\\'&&i+3<input.len()&&input[i+1..i+4].iter().all(|b|matches!(b,b'0'..=b'7')){let n=((input[i+1]-b'0')*64+(input[i+2]-b'0')*8+(input[i+3]-b'0')) as u8;out.push(n);i+=4;}else{out.push(input[i]);i+=1;}}let s=String::from_utf8_lossy(&out).to_string();s.strip_prefix("./").unwrap_or(&s).to_owned()}
async fn archive_listing(source:&Path,cfg:&RenderConfig)->Result<Vec<Value>>{
    let mut cmd=Command::new("bsdtar");cmd.args(["-cf","-","--format=mtree","--options=!all,type,size,time"]).arg(format!("@{}",source.display()));
    let output=render_process::run(cmd,cfg.timeout.min(Duration::from_secs(60)),16*1024*1024).await?;if !output.status.success(){bail!("archive-list-failed")}
    let mut entries=Vec::new();for line in output.stdout.split(|b|*b==b'\n'){let line=line.strip_suffix(b"\r").unwrap_or(line);if line.is_empty()||line.starts_with(b"#")||line.starts_with(b"/set"){continue}let mut split=line.splitn(2,|b|*b==b' ');let name=split.next().unwrap_or_default();let rest=split.next().unwrap_or_default();let mut directory=false;let mut size=0i64;let mut modified=0i64;for token in rest.split(|b|*b==b' '){if let Some(pos)=token.iter().position(|b|*b==b'='){let(k,rv)=token.split_at(pos);let v=&rv[1..];match k{b"type"=>directory=v==b"dir",b"size"=>size=std::str::from_utf8(v).ok().and_then(|s|s.parse().ok()).unwrap_or(0),b"time"=>modified=std::str::from_utf8(v).ok().and_then(|s|s.split('.').next()).and_then(|s|s.parse().ok()).unwrap_or(0),_=>{}}}}entries.push(json!({"name":mtree_unescape(name),"directory":directory,"size":size,"modified":modified}));if entries.len()>=cfg.archive_max_entries{break}}
    Ok(entries)
}
fn valid_member(name:&str)->bool{!name.is_empty()&&!name.starts_with('/')&&!name.contains('\\')&&!name.chars().any(|c|matches!(c,'*'|'?'|'['|']'))&&name.split('/').filter(|p|!p.is_empty()).all(|p|!matches!(p,"."|".."))}
async fn extract_member(source:&Path,name:&str,cfg:&RenderConfig)->Result<Vec<u8>>{if !valid_member(name){bail!("archive-member-invalid")};let listed=archive_listing(source,cfg).await?.into_iter().find(|e|e["name"].as_str().map(|s|s.trim_end_matches('/'))==Some(name.trim_end_matches('/'))).context("archive-member-missing")?;if listed["directory"].as_bool().unwrap_or(false){bail!("archive-member-is-directory")};let mut cmd=Command::new("bsdtar");cmd.args(["-xOf"]).arg(source).args(["--",name]);let size=listed["size"].as_u64().context("archive-member-size-mismatch")?;if size>cfg.max_output as u64{bail!("member-too-large")};let output=render_process::run(cmd,cfg.timeout,size as usize).await?;if !output.status.success(){bail!("archive-member-missing")};if output.stdout.len() as u64!=size{bail!("archive-member-size-mismatch")};Ok(output.stdout)}

async fn render(State(cfg):State<Arc<RenderConfig>>,uri:axum::http::Uri,headers:HeaderMap,body:Body)->Response{
    if cfg.secret.is_empty()||headers.get("x-docrender-auth").and_then(|v|v.to_str().ok())!=Some(cfg.secret.as_str()){return err(StatusCode::FORBIDDEN,"forbidden")}
    let endpoint=uri.path();if !matches!(endpoint,"/render/pdf"|"/render/pptx"|"/render/image"|"/render/archive"|"/render/thumbnail"|"/render/member"|"/render/text"){return err(StatusCode::NOT_FOUND,"not-found")}
    let suffix=headers.get("x-docrender-suffix").and_then(|v|v.to_str().ok()).unwrap_or("").to_ascii_lowercase();if !suffix.starts_with('.')||suffix.len()>12||!suffix[1..].chars().all(|c|c.is_ascii_alphanumeric()){return err(StatusCode::BAD_REQUEST,"bad-suffix")}
    let lane=if endpoint=="/render/text"&&text_thumb_suffixes().contains(suffix.as_str()){&cfg.text_slots}else{&cfg.slots};
    let _permit=match lane.try_acquire(){Ok(v)=>v,Err(_)=>{let mut response=err(StatusCode::SERVICE_UNAVAILABLE,"render-busy");response.headers_mut().insert("retry-after","1".parse().unwrap());return response}};
    let workspace=match tempfile::tempdir(){Ok(v)=>v,Err(_)=>return err(StatusCode::INTERNAL_SERVER_ERROR,"render-io")};let source=workspace.path().join(format!("input{suffix}"));
    match timeout(cfg.timeout,write_body(body,&source,cfg.max_body)).await {Err(_)=>return err(StatusCode::GATEWAY_TIMEOUT,"render-timeout"),Ok(Ok(0))=>return err(StatusCode::PAYLOAD_TOO_LARGE,"body-too-large"),Ok(Ok(_))=>{},Ok(Err(e)) if e.to_string().contains("body-too-large")=>return err(StatusCode::PAYLOAD_TOO_LARGE,"body-too-large"),Ok(Err(_))=>return err(StatusCode::BAD_REQUEST,"short-body")}
    let result:Result<(Vec<u8>,&'static str)>=match timeout(cfg.timeout,async{
        match endpoint{
            "/render/pptx"=>{if suffix!=".pptx"{bail!("unsupported-suffix")};let p=convert_office(&source,workspace.path(),"pptx",&cfg).await?;Ok((read_rendered(&p,cfg.max_output).await?,"application/vnd.openxmlformats-officedocument.presentationml.presentation"))},
            "/render/pdf"=>{if !office_suffixes().contains(suffix.as_str()){bail!("unsupported-suffix")};let p=convert_office(&source,workspace.path(),"pdf",&cfg).await?;Ok((read_rendered(&p,cfg.max_output).await?,"application/pdf"))},
            "/render/image"=>{if !image_suffixes().contains(suffix.as_str()){bail!("unsupported-suffix")};let p=convert_image(&source,workspace.path(),&cfg).await?;Ok((read_rendered(&p,cfg.max_output).await?,"image/jpeg"))},
            "/render/thumbnail"=>{let edge=headers.get("x-docrender-edge").and_then(|v|v.to_str().ok()).and_then(|v|v.parse::<u32>().ok()).unwrap_or(320).clamp(64,1024);let p=if text_thumb_suffixes().contains(suffix.as_str()){convert_text_thumbnail(&source,workspace.path(),edge,&cfg).await?}else{let mut allowed=image_suffixes();allowed.extend(office_suffixes());allowed.insert(".pdf");if !allowed.contains(suffix.as_str()){bail!("unsupported-suffix")};convert_thumbnail(&source,workspace.path(),&suffix,edge,&cfg).await?};Ok((read_rendered(&p,cfg.max_output).await?,"image/jpeg"))},
            "/render/archive"=>{if !archive_suffixes().contains(suffix.as_str()){bail!("unsupported-suffix")};Ok((serde_json::to_vec(&json!({"entries":archive_listing(&source,&cfg).await?}))?,"application/json; charset=utf-8"))},
            "/render/member"=>{if !archive_suffixes().contains(suffix.as_str()){bail!("unsupported-suffix")};let encoded=headers.get("x-docrender-member").and_then(|v|v.to_str().ok()).context("bad-member")?;let member=String::from_utf8(URL_SAFE_NO_PAD.decode(encoded).context("bad-member")?).context("bad-member")?;let data=extract_member(&source,&member,&cfg).await?;if data.len() as u64>cfg.max_body{bail!("member-too-large")};if let Some(expected)=headers.get("x-docrender-member-size").and_then(|v|v.to_str().ok()).and_then(|v|v.parse::<usize>().ok()){if expected!=data.len(){bail!("member-size-mismatch")}}Ok((data,"application/octet-stream"))},
            "/render/text"=>{let(text,truncated)=extract_text(&source,workspace.path(),&suffix,&cfg).await?;Ok((serde_json::to_vec(&json!({"v":1,"text":text,"truncated":truncated}))?,"application/json; charset=utf-8"))},
            _=>bail!("not-found")
        }
    }).await{Ok(v)=>v,Err(_)=>Err(anyhow::anyhow!("render-timeout"))};
    match result{Ok((data,ct))=>reply(StatusCode::OK,data,ct),Err(e)=>{let code=e.to_string();if code.contains("render-timeout"){err(StatusCode::GATEWAY_TIMEOUT,"render-timeout")}else if code.contains("render-output-too-large"){err(StatusCode::PAYLOAD_TOO_LARGE,"render-output-too-large")}else if code.contains("unsupported-suffix"){err(StatusCode::UNSUPPORTED_MEDIA_TYPE,"unsupported-suffix")}else if code.contains("member-too-large"){err(StatusCode::PAYLOAD_TOO_LARGE,"member-too-large")}else if code.contains("member-size-mismatch"){err(StatusCode::CONFLICT,"member-size-mismatch")}else if code.contains("bad-member"){err(StatusCode::BAD_REQUEST,"bad-member")}else if endpoint=="/render/text"{err(StatusCode::UNPROCESSABLE_ENTITY,"text-extract-failed")}else{json_reply(StatusCode::UNPROCESSABLE_ENTITY,json!({"error":code.chars().take(300).collect::<String>()}))}}}
}

pub async fn run() -> Result<()> {
    let host=std::env::var("DOCRENDER_HOST").unwrap_or_else(|_|"0.0.0.0".into());let port=std::env::var("DOCRENDER_PORT").ok().and_then(|v|v.parse::<u16>().ok()).unwrap_or(8090);
    let cfg=Arc::new(RenderConfig{secret:std::env::var("DOCRENDER_SECRET").unwrap_or_default(),max_body:std::env::var("DOCRENDER_MAX_BODY").ok().and_then(|v|v.parse::<u64>().ok()).unwrap_or(256*1024*1024).clamp(1024,1024*1024*1024),timeout:Duration::from_secs(std::env::var("DOCRENDER_TIMEOUT").ok().and_then(|v|v.parse::<u64>().ok()).unwrap_or(120).clamp(1,600)),preview_edge:std::env::var("DOCRENDER_PREVIEW_EDGE").ok().and_then(|v|v.parse().ok()).unwrap_or(1600),archive_max_entries:std::env::var("DOCRENDER_ARCHIVE_MAX_ENTRIES").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(20_000).clamp(1,100_000),text_max:std::env::var("DOCRENDER_TEXT_MAX_BYTES").ok().and_then(|v|v.parse().ok()).unwrap_or(4*1024*1024).clamp(64*1024,16*1024*1024),
        max_output:std::env::var("DOCRENDER_MAX_OUTPUT_BYTES").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(256*1024*1024).clamp(1024,1024*1024*1024),
        slots:Arc::new(tokio::sync::Semaphore::new(std::env::var("DOCRENDER_CONCURRENCY").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(2).clamp(1,8))),
        text_slots:Arc::new(tokio::sync::Semaphore::new(2))});
    let app=Router::new().route("/health",get(health)).route("/render/{*rest}",post(render)).with_state(cfg);
    let listener=tokio::net::TcpListener::bind(format!("{host}:{port}")).await?;axum::serve(listener,app).await?;Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn extracted_text_is_bounded_and_control_char_safe(){let(text,truncated)=normalized_text(b"hello\0world\r\nmore",12);assert!(truncated);assert_eq!(text,"hello world\n");assert!(!text.contains('\0'));}
}


#[cfg(test)]
mod qa9_process_tests {
    use super::*;
    fn shell(script: &str) -> Command {
        let mut c=Command::new("sh");c.args(["-c",script]);c
    }
    #[tokio::test]
    async fn successful_output_and_status_are_preserved() {
        let out=run_cmd(shell("printf success; printf diagnostic >&2; exit 7"),Duration::from_secs(2)).await.unwrap();
        assert_eq!(out.stdout,b"success");assert_eq!(out.stderr,b"diagnostic");assert_eq!(out.status.code(),Some(7));
    }
    #[tokio::test]
    async fn timeout_prevents_late_descendant_write() {
        let d=tempfile::tempdir().unwrap();let marker=d.path().join("late");
        let mut cmd=shell("(sleep 0.4; printf late >\"$1\") & wait");cmd.arg("fixture").arg(&marker);
        assert!(run_cmd(cmd,Duration::from_millis(100)).await.is_err());
        tokio::time::sleep(Duration::from_millis(550)).await;
        assert!(!marker.exists(),"timed-out converter descendants must not keep writing");
    }
    #[tokio::test]
    async fn caller_cancellation_prevents_late_descendant_write() {
        let d=tempfile::tempdir().unwrap();let started=d.path().join("started");let late=d.path().join("late");
        let mut cmd=shell("printf ready >\"$1\"; (sleep 0.5; printf late >\"$2\") & wait");cmd.arg("fixture").arg(&started).arg(&late);
        let task=tokio::spawn(async move{run_cmd(cmd,Duration::from_secs(3)).await});
        for _ in 0..100 {if started.exists(){break}tokio::time::sleep(Duration::from_millis(5)).await;}
        assert!(started.exists());task.abort();assert!(task.await.unwrap_err().is_cancelled());
        tokio::time::sleep(Duration::from_millis(650)).await;
        assert!(!late.exists(),"cancelled converter descendants must not keep writing");
    }
    #[tokio::test]
    async fn diagnostic_stdout_is_bounded() {
        let result=run_cmd(shell("head -c 2097152 /dev/zero"),Duration::from_secs(3)).await;
        assert!(result.is_err(),"converter diagnostic stdout must not be collected without a budget");
    }
    #[tokio::test]
    async fn diagnostic_stderr_is_bounded() {
        let result=run_cmd(shell("head -c 262144 /dev/zero >&2"),Duration::from_secs(3)).await;
        assert!(result.is_err(),"converter stderr must not be collected without a budget");
    }
    #[tokio::test]
    async fn stdout_at_the_limit_is_not_truncated() {
        let out=run_cmd(shell("head -c 1048576 /dev/zero"),Duration::from_secs(3)).await.unwrap();
        assert_eq!(out.stdout.len(),1048576);assert!(out.status.success());
    }
    #[tokio::test]
    async fn zero_stdout_keeps_binary_stderr() {
        let out=run_cmd(shell("printf '\\000\\377' >&2"),Duration::from_secs(2)).await.unwrap();
        assert!(out.stdout.is_empty());assert_eq!(out.stderr,vec![0,255]);
    }
    #[tokio::test]
    async fn missing_program_is_an_error() {
        let cmd=Command::new("/shnas-qa9-nonexistent-executable");
        assert!(run_cmd(cmd,Duration::from_secs(1)).await.is_err());
    }
}

#[cfg(test)]
mod qa9_output_tests {
    use super::*;
    #[tokio::test]
    async fn result_files_are_bounded_before_return() {
        let dir=tempfile::tempdir().unwrap();let p=dir.path().join("output");
        fs::write(&p,b"hello").await.unwrap();
        assert_eq!(read_rendered(&p,5).await.unwrap(),b"hello");
        assert!(read_rendered(&p,4).await.unwrap_err().to_string().contains("render-output-too-large"));
    }
    #[tokio::test]
    async fn result_symlinks_are_not_followed() {
        let dir=tempfile::tempdir().unwrap();let p=dir.path().join("output");let link=dir.path().join("link");
        fs::write(&p,b"private").await.unwrap();std::os::unix::fs::symlink(&p,&link).unwrap();
        assert!(read_rendered(&link,100).await.is_err());
    }
}
